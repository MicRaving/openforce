// SPDX-License-Identifier: GPL-3.0-or-later
//! The mod browser: the Mods section's repository pages (MODREPO rev. 2, the plan's §9.1),
//! built on `sf-modrepo` (the signed index, trust, resolver, download, verify, transaction
//! and apply decision) and `sf-mod`'s file-only core (`.repo/state.json`, the journal and
//! its recovery, the handover list, the apply marker).
//!
//! # What the pages are
//!
//! The Mods section gets a tab row - **Installed** | **Browse** | **Updates (n)** |
//! **Sources** - and, when the game hands a LAN mismatch over, **Handover**:
//!
//! * [`browse`] - search, filters, sort over the verified index; a row opens [`details`].
//! * [`details`] - one mod: summary, description (plain text), authors, licence, releases,
//!   dependencies, conflicts, compat, author key, hosts, hot or restart.
//! * [`plan`] - every action in order, the download total, disk after, warnings, first-time
//!   keys, and what happens with the running game ("applies now" / "applies at restart").
//! * [`progress`] - per item: waiting, downloading <host>, verifying, prepared, applied;
//!   errors inline with Retry.
//! * [`sources`] - the online switch (off until enabled, with its notice), repositories
//!   (status, serial, root fingerprint; Add by URL + fingerprint, Remove, Enable), the cache
//!   and Clear, and the bundle export/import.
//! * [`handover`] - the list the game wrote on a LAN mismatch: the diff, the stale checks
//!   (older than 24 h asks, N3), the repositories the host names (offered, never added
//!   silently, N1), the exact plan, the restore point (N2) and the relaunch into the join.
//! * [`apply`] - what waits to be applied: the marker the setup wrote, **Restart now**
//!   (writes `restart: true`; the game quits at its main menu, N4).
//!
//! # Where the files are
//!
//! Everything under `<install>/.repo/` (`sf_mod::repo_state::repo_dir`): `trust.json`,
//! `indexes/<repo>/`, `state.json`, `cache/`, `rollback/`, `profiles/before-handover.json`,
//! `journal.json`, `lock`, `pending-apply.json` and `handover.json` (plan §5).
//!
//! # Capture-only states
//!
//! A `repo:*` script step drives the same handlers a click does. Two states a shot needs
//! cannot happen without the network it is proving against, so the script names them:
//! `repo:offline` shows the offline state with the cached list, and `repo:pause:BYTES` /
//! `repo:release` drive the fixture server's pause knob (feature `repo-fixture`).

pub mod apply;
pub mod browse;
pub mod details;
pub mod handover;
pub mod plan;
pub mod progress;
pub mod sources;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

use sf_fetch::{CancelToken, Policy, UreqFetch};
use sf_mod::apply::{HotCandidate, HotContext, HotVerdict};
use sf_mod::{LoadList, ModFiles, PendingApply, RepoState};
use sf_modrepo::download::{download_release, DownloadProgress};
use sf_modrepo::index::IndexDoc;
use sf_modrepo::install::{self, ApplyMode, InstallStep};
use sf_modrepo::store::RepoLayout;
use sf_modrepo::trust::TrustStore;
use sf_modrepo::{cache, handover_flow, refresh, resolve, store};

pub use apply::ApplyPage;
pub use browse::Browse;
pub use details::Details;
pub use handover::HandoverPage;
pub use plan::{PlanData, PlanPage, PlanRow};
pub use progress::Progress;
pub use sources::Sources;

/// The Mods section's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    /// Today's list (load order, switch, arrows, Remove, imports) plus the repository-
    /// installed group.
    #[default]
    Installed,
    Browse,
    Updates,
    Sources,
    /// Only while a handover is open.
    Handover,
}

impl Tab {
    pub fn label(self, updates: usize) -> String {
        match self {
            Tab::Installed => "Installed".to_string(),
            Tab::Browse => "Browse".to_string(),
            Tab::Updates => {
                if updates == 0 {
                    "Updates".to_string()
                } else {
                    format!("Updates ({updates})")
                }
            }
            Tab::Sources => "Sources".to_string(),
            Tab::Handover => "Handover".to_string(),
        }
    }

    /// Every tab of the row (Handover only when it is open).
    pub fn row(handover: bool) -> Vec<Tab> {
        let mut tabs = vec![Tab::Installed, Tab::Browse, Tab::Updates, Tab::Sources];
        if handover {
            tabs.push(Tab::Handover);
        }
        tabs
    }

    pub fn parse(text: &str) -> Option<Tab> {
        match text.trim().to_ascii_lowercase().as_str() {
            "installed" => Some(Tab::Installed),
            "browse" => Some(Tab::Browse),
            "updates" => Some(Tab::Updates),
            "sources" => Some(Tab::Sources),
            "handover" => Some(Tab::Handover),
            _ => None,
        }
    }
}

/// What the command line asks the browser to open on (`--browse`, `--filter`,
/// `--mods-handover`, `--modrepo-fixture`).
#[derive(Clone, Debug, Default)]
pub struct OpenOptions {
    pub browse: bool,
    pub filter: Option<String>,
    pub handover: Option<PathBuf>,
    /// The fixture repository's folder (feature `repo-fixture`; the setup shots only).
    pub fixture: Option<PathBuf>,
}

/// The read-only facts every page draws from.
pub struct Shared<'a> {
    pub indexes: &'a [IndexDoc],
    /// The repository id of each index, in `indexes`' order.
    pub index_ids: &'a [String],
    pub state: &'a RepoState,
    pub list: &'a LoadList,
    /// The player switched online browsing off, or a refresh last failed: the cached list
    /// is shown greyed.
    pub offline: bool,
    /// The ids in the load list (installed, switched on or off).
    pub present: &'a BTreeSet<String>,
}

impl Shared<'_> {
    /// Every installed version of `id`, from the state row or the load list.
    pub fn installed_version(&self, id: &str) -> Option<String> {
        self.state
            .get(id)
            .map(|row| row.version.to_string())
            .or_else(|| {
                self.list
                    .entries
                    .iter()
                    .find(|entry| entry.id == id)
                    .map(|_| "installed locally".to_string())
            })
    }
}

/// What a page asked for; the window carries it out (it owns the workers and the files).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open one mod's details.
    Open(String),
    /// Install (or update) this mod: resolve, download, prepare.
    Install(String),
    /// Update every mod with a newer release.
    UpdateAll,
    /// Remove one mod (a transaction).
    Remove(String),
    /// Restore one mod's previous version.
    Rollback(String),
    /// Pin or unpin one mod.
    Pin(String, bool),
    /// Restore the mods the handover restore point saved.
    RestoreProfile,
    /// Refresh every enabled repository.
    Refresh,
    /// Add a repository by URL and root fingerprint (the player typed both).
    AddRepo { url: String, fingerprint: String },
    /// Remove a repository.
    RemoveRepo(String),
    /// Enable or disable a repository.
    EnableRepo(String, bool),
    /// Switch online browsing on or off.
    Online(bool),
    /// Accept the plan on the plan page.
    AcceptPlan,
    /// Leave the plan page.
    CancelPlan,

    /// Delete the cache.
    ClearCache,
    /// Export the cache as a bundle into this folder.
    ExportBundle(PathBuf),
    /// Import a bundle from this folder.
    ImportBundle(PathBuf),
    /// Install a package from a file.
    InstallFile(PathBuf),
    /// Use the stale handover list anyway (N3).
    UseHandoverAnyway,
    /// Add the repository the host named (N1: the player pressed Add).
    AddHostRepo(sf_mod::RepoRef),
    /// Fix what can be fixed of the handover plan.
    FixHandoverAnyway,
    /// Build and apply the handover plan.
    AcceptHandover,
    /// Write the restart request.
    RestartNow,
    /// Start the game (no game running).
    StartGame,
    /// Relaunch into the host's join.
    JoinNow,
    /// Nothing.
    None,
}

/// The plan a worker built, ready for the plan page.
pub struct PlanReady {
    pub id: String,
    pub rows: Vec<PlanRow>,
    pub warnings: Vec<String>,
    pub mode: ApplyMode,
    pub total: u64,
    pub new_keys: Vec<String>,
    pub apply_plan: sf_mod::ApplyPlan,
    pub pending: PendingApply,
    /// The plan came from a handover (the page is the Handover tab's).
    pub handover: bool,
}

/// What a worker reports.
enum Net {
    /// One refresh per repository: `(repo, outcome or error)`.
    Refreshed(Vec<(String, Result<refresh::RefreshOutcome, String>)>),
    /// A download's progress.
    Bytes { id: String, done: u64, total: u64 },
    /// Downloading and preparing ended: the plan, or the failure.
    Planned(Box<Result<PlanReady, String>>),
    /// A transaction ran (or failed).
    Applied(Result<String, String>),
}

/// The fixture server the shots run against (feature `repo-fixture`).
#[cfg(feature = "repo-fixture")]
pub struct Fixture {
    pub server: sf_fetch::testkit::LocalServer,
}

/// The mod browser's state.
pub struct Repo {
    pub tab: Tab,
    pub browse: Browse,
    pub details: Details,
    pub plan: PlanPage,
    pub progress: Progress,
    pub sources: Sources,
    pub handover: HandoverPage,
    pub apply: ApplyPage,
    /// The install folder the pages are open for.
    location: PathBuf,
    /// The location the files were last read for.
    loaded_for: String,
    state: RepoState,
    trust: TrustStore,
    indexes: Vec<IndexDoc>,
    index_ids: Vec<String>,
    list: LoadList,
    /// The one line under the tab row (what was done or found).
    pub line: String,
    /// The failure shown in the warning colour.
    pub error: String,
    /// The running worker.
    net: Option<Receiver<Net>>,
    /// The cached list is shown as offline (a failed refresh, or `repo:offline`).
    offline: bool,
    /// The capture-only offline state (`repo:offline`).
    forced_offline: bool,
    /// The fixture server (feature `repo-fixture`).
    #[cfg(feature = "repo-fixture")]
    fixture: Option<Fixture>,
    /// The fixture folder the shots build the repository from.
    fixture_dir: Option<PathBuf>,
    /// The loaded handover's plan lines were built.
    /// A launcher action the window takes after the frame (Start game, Join now).
    launch: Option<Action>,
    /// What a finished plan left to do: start the game, or restart for it to apply.
    done: Option<Done>,
    /// A script step holding the script until a state arrives (the shots: `repo:wait:plan`,
    /// `repo:wait:done`), and how many frames it has waited.
    blocking: Option<(Block, u64)>,
}

/// What a holding script step waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    /// The refresh (or whatever worker runs) is over.
    Refresh,
    /// The plan page is shown.
    Plan,
    /// The apply (or the restart request) is done.
    Done,
}

/// The most frames a holding step waits (a stuck worker ends the hold, never the window).
const BLOCK_MAX_FRAMES: u64 = 1_000_000;

/// The line and button after a plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    /// The change waits for a restart.
    pub restart: bool,
    pub line: String,
}

impl Default for Repo {
    fn default() -> Self {
        Repo::new()
    }
}

impl Repo {
    pub fn new() -> Repo {
        Repo {
            tab: Tab::Installed,
            browse: Browse::default(),
            details: Details::default(),
            plan: PlanPage::default(),
            progress: Progress::default(),
            sources: Sources::default(),
            handover: HandoverPage::default(),
            apply: ApplyPage::default(),
            location: PathBuf::new(),
            loaded_for: String::new(),
            state: RepoState::default(),
            trust: TrustStore::default(),
            indexes: Vec::new(),
            index_ids: Vec::new(),
            list: LoadList::default(),
            line: String::new(),
            error: String::new(),
            net: None,
            offline: false,
            forced_offline: false,
            #[cfg(feature = "repo-fixture")]
            fixture: None,
            fixture_dir: None,
            launch: None,
            done: None,
            blocking: None,
        }
    }

    /// A script step waits for a state (the window keeps drawing and does not advance the
    /// script until it arrives).
    pub fn blocked(&self) -> bool {
        let Some((block, frames)) = self.blocking else {
            return false;
        };
        if frames >= BLOCK_MAX_FRAMES {
            return false;
        }
        match block {
            Block::Refresh => self.net.is_some(),
            Block::Plan => !self.plan.open && self.error.is_empty(),
            Block::Done => self.net.is_some(),
        }
    }

    /// One frame of a holding step: counts, and ends the hold when its state arrived.
    fn tick_block(&mut self) {
        let Some((_, frames)) = &mut self.blocking else {
            return;
        };
        *frames = frames.saturating_add(1);
        if !self.blocked() {
            self.blocking = None;
        }
    }

    /// The launcher action of the last frame, if any (the window starts the game or the join).
    pub fn take_launch(&mut self) -> Option<Action> {
        self.launch.take()
    }

    /// Open the browser with the command line's options: `--browse [--filter]` shows the
    /// Browse tab with the filter, `--mods-handover` loads the game's list.
    pub fn open(&mut self, options: &OpenOptions) {
        if options.browse {
            self.tab = Tab::Browse;
        }
        if let Some(filter) = &options.filter {
            self.tab = Tab::Browse;
            self.browse.apply_filter_text(filter);
        }
        if let Some(path) = &options.handover {
            self.handover.load_file(path);
            self.tab = Tab::Handover;
        }
        self.fixture_dir = options.fixture.clone();
    }

    /// Whether anything runs that the window must keep drawing for.
    pub fn busy(&self) -> bool {
        self.net.is_some()
    }

    /// The layout of the install the pages are open for.
    fn layout(&self) -> RepoLayout {
        RepoLayout::new(&self.location)
    }

    /// The transport policy: loopback http only when the fixture repository runs (the shots),
    /// else the https-only default.
    fn policy(&self) -> Policy {
        if self.fixture_dir.is_some() {
            Policy::loopback_test()
        } else {
            Policy::default()
        }
    }

    /// Read `trust.json`, the verified indexes, `state.json` and `mods.json` for `location`
    /// (once per location).
    pub fn ensure_loaded(&mut self, location: &str) {
        let root = PathBuf::from(location.trim());
        if self.loaded_for == location && self.location == root {
            return;
        }
        self.location = root.clone();
        self.loaded_for = location.to_string();
        // The fixture server first: it writes the trust store the pages then read.
        self.start_fixture();
        let layout = RepoLayout::new(&root);
        self.trust = TrustStore::load(&root).unwrap_or_default();
        self.reload_state();
        self.reload_indexes();
        self.sources.load(&layout, &self.trust);
        self.apply.load(&root);
        // The handover file the game wrote waits in `.repo/handover.json` when the command
        // line named none.
        if self.handover.empty() {
            if let Ok(Some(handover)) = layout.handover() {
                self.handover.set(handover);
                self.tab = Tab::Handover;
            }
        }
    }

    /// Start the fixture repository server (feature `repo-fixture`): the setup shots only.
    fn start_fixture(&mut self) {
        #[cfg(feature = "repo-fixture")]
        {
            let Some(dir) = self.fixture_dir.clone() else {
                return;
            };
            if self.fixture.is_some() {
                return;
            }
            match sf_fetch::testkit::LocalServer::serve_dir(&dir) {
                Ok(server) => {
                    let url = format!("http://{}/", server.addr());
                    let root_text = std::fs::read(dir.join("root.json")).unwrap_or_default();
                    let fingerprint = sf_modrepo::root::RootDoc::parse(&root_text)
                        .map(|root| root.fingerprint())
                        .unwrap_or_default();
                    let repo = sf_modrepo::trust::TrustedRepo {
                        id: "fixture".to_string(),
                        name: Some("Fixture mods".to_string()),
                        url,
                        mirrors: Vec::new(),
                        root_fingerprint: fingerprint,
                        enabled: true,
                        last_serial: 0,
                        revoked_serial: 0,
                        last_refresh: None,
                        author_pins: Vec::new(),
                    };
                    self.trust.repositories = vec![repo];
                    self.trust.online_browsing = true;
                    let _ = self.trust.save(&self.location);
                    self.fixture = Some(Fixture { server });
                    self.line = "fixture repository (the setup shots)".to_string();
                }
                Err(e) => self.error = format!("the fixture repository did not start: {e}"),
            }
        }
        #[cfg(not(feature = "repo-fixture"))]
        {
            if self.fixture_dir.is_some() {
                self.error =
                    "--modrepo-fixture needs a build with the repo-fixture feature".to_string();
            }
        }
    }

    fn reload_state(&mut self) {
        let root = self.location.clone();
        self.state = RepoState::load(&root).unwrap_or_default();
        self.list = LoadList::load(&root).ok().flatten().unwrap_or_default();
    }

    fn reload_indexes(&mut self) {
        self.indexes.clear();
        self.index_ids.clear();
        let layout = self.layout();
        let today = sf_modrepo::text::today();
        let _ = today;
        for repo in &self.trust.repositories {
            if let Ok(Some((index, _notes))) = store::load_index(&layout, &repo.id) {
                self.indexes.push(index);
                self.index_ids.push(repo.id.clone());
            }
        }
        // The fixture repository is served on a port chosen when it starts, so the shot
        // index's file URLs are pointed at it here (the file name is the URL's last part).
        #[cfg(feature = "repo-fixture")]
        if let Some(fixture) = &self.fixture {
            let base = format!("http://{}/", fixture.server.addr());
            for index in &mut self.indexes {
                for entry in &mut index.mods {
                    for release in &mut entry.releases {
                        for url in &mut release.urls {
                            if let Some(name) = url.rsplit('/').next() {
                                if !name.is_empty() {
                                    *url = format!("{base}{name}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// The ids in the load list.
    fn present(&self) -> BTreeSet<String> {
        self.list
            .entries
            .iter()
            .map(|entry| entry.id.clone())
            .collect()
    }

    /// A repo step of a capture run: `repo:tab:browse`, `repo:search:TEXT`,
    /// `repo:filter:KEY=V`, `repo:open:ID`, `repo:install`, `repo:accept`, `repo:release`,
    /// `repo:pause:BYTES`, `repo:offline`, `repo:refresh`.
    pub fn script(&mut self, text: &str) {
        let text = text.trim();
        let (verb, rest) = text.split_once(':').unwrap_or((text, ""));
        let rest = rest.trim();
        match verb {
            "tab" => {
                if let Some(tab) = Tab::parse(rest) {
                    self.tab = tab;
                }
            }
            "search" => {
                self.browse.search = rest.to_string();
                self.tab = Tab::Browse;
            }
            "filter" => {
                self.browse.apply_filter_text(rest);
                self.tab = Tab::Browse;
            }
            "open" => {
                self.details.open(rest.to_string());
                self.tab = Tab::Browse;
            }
            "install" => {
                let id = if rest.is_empty() {
                    self.details.id.clone()
                } else {
                    rest.to_string()
                };
                if !id.is_empty() {
                    self.start_install(id, false);
                }
            }
            "accept" => self.start_accept(),
            "refresh" => self.start_refresh(),
            "wait" => {
                self.blocking = match rest {
                    "refresh" => Some((Block::Refresh, 0)),
                    "plan" => Some((Block::Plan, 0)),
                    "done" => Some((Block::Done, 0)),
                    other => {
                        self.error =
                            format!("repo:wait takes refresh, plan or done, not '{other}'");
                        None
                    }
                }
            }
            "offline" => {
                self.forced_offline = true;
                self.line = "offline - showing the cached list".to_string();
            }
            "progress-demo" => {
                // A capture-only state: the strip's four states as they read during an
                // install, without a live transfer (a shot cannot hold one still).
                self.progress.begin("emberdeep_maps".to_string());
                self.progress.bytes("emberdeep_maps", 600_000, 1_501_160);
                self.progress.demo(vec![
                    (
                        "greyfell_extended".to_string(),
                        progress::ItemState::Waiting,
                    ),
                    ("clean_ui".to_string(), progress::ItemState::Prepared),
                ]);
                self.line = "downloading...".to_string();
            }
            "pause" =>
            {
                #[cfg(feature = "repo-fixture")]
                if let Some(fixture) = &self.fixture {
                    if let Ok(n) = rest.parse::<u64>() {
                        fixture.server.pause_after(n);
                    }
                }
            }
            "release" =>
            {
                #[cfg(feature = "repo-fixture")]
                if let Some(fixture) = &self.fixture {
                    fixture.server.release();
                }
            }
            other => self.error = format!("unknown repo step '{other}'"),
        }
    }

    /// The tab row alone (the Mods section draws it above today's Installed list).
    pub fn tabs_ui(&mut self, ui: &mut egui::Ui) {
        self.tabs(ui);
    }

    /// The selected tab's body. The Installed tab's list is `browser.rs`'s; this draws its
    /// repository group.
    pub fn body_ui(&mut self, ui: &mut egui::Ui, location: &str) -> Option<Action> {
        self.ensure_loaded(location);
        self.poll();
        let action = match self.tab {
            Tab::Installed => Some(self.installed_ui(ui)),
            Tab::Browse => {
                let action = {
                    let present = self.present();
                    let shared = Shared {
                        indexes: &self.indexes,
                        index_ids: &self.index_ids,
                        state: &self.state,
                        list: &self.list,
                        offline: self.offline_state(),
                        present: &present,
                    };
                    let mut action = self.browse.ui(ui, &shared);
                    if !self.details.id.is_empty() {
                        if let Some(details) = self.details.ui(ui, &shared) {
                            action = details;
                        }
                    }
                    action
                };
                if let Action::Open(id) = &action {
                    self.details.open(id.clone());
                }
                Some(action)
            }
            Tab::Updates => Some(self.updates_ui(ui)),
            Tab::Sources => {
                let present = self.present();
                let shared = Shared {
                    indexes: &self.indexes,
                    index_ids: &self.index_ids,
                    state: &self.state,
                    list: &self.list,
                    offline: self.offline_state(),
                    present: &present,
                };
                Some(self.sources.ui(ui, &shared))
            }
            Tab::Handover => {
                let present = self.present();
                let shared = Shared {
                    indexes: &self.indexes,
                    index_ids: &self.index_ids,
                    state: &self.state,
                    list: &self.list,
                    offline: self.offline_state(),
                    present: &present,
                };
                Some(self.handover.ui(ui, &shared))
            }
        };
        let action = {
            let present = self.present();
            let shared = Shared {
                indexes: &self.indexes,
                index_ids: &self.index_ids,
                state: &self.state,
                list: &self.list,
                offline: self.offline_state(),
                present: &present,
            };
            self.plan.ui(ui, &shared).or(action)
        };
        self.progress.ui(ui);
        let mut done_action = Action::None;
        if let Some(done) = self.done.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(&done.line).small());
                if done.restart {
                    if ui.button("Restart now").clicked() {
                        done_action = Action::RestartNow;
                    }
                } else if ui.button("Start game").clicked() {
                    done_action = Action::StartGame;
                }
                if ui.small_button("Dismiss").clicked() {
                    self.done = None;
                }
            });
        }
        let apply_action = self.apply.ui(ui);
        if !self.line.is_empty() {
            ui.label(egui::RichText::new(&self.line).small());
        }
        if !self.error.is_empty() {
            ui.label(
                egui::RichText::new(&self.error)
                    .small()
                    .color(ui.visuals().warn_fg_color),
            );
        }
        let mut taken = self.take(action);
        let mut extras = Vec::new();
        extras.extend(apply_action);
        if !matches!(done_action, Action::None) {
            extras.push(done_action);
        }
        for extra in extras {
            if let Some(one) = self.take(Some(extra)) {
                taken = Some(one);
            }
        }
        taken
    }

    fn offline_state(&self) -> bool {
        self.offline || self.forced_offline || !self.trust.online_browsing
    }

    /// The tab row.
    fn tabs(&mut self, ui: &mut egui::Ui) {
        let updates = self.updates_count();
        ui.horizontal_wrapped(|ui| {
            for tab in Tab::row(self.handover.open()) {
                if ui
                    .selectable_label(self.tab == tab, tab.label(updates))
                    .clicked()
                {
                    self.tab = tab;
                }
            }
        });
        ui.add_space(2.0);
    }

    /// The number of installed mods with a newer release.
    fn updates_count(&self) -> usize {
        let state = &self.state;
        let mut count = 0;
        for index in &self.indexes {
            for entry in &index.mods {
                let Some(row) = state.get(&entry.id) else {
                    continue;
                };
                if row.pinned {
                    continue;
                }
                if entry
                    .latest()
                    .is_some_and(|release| release.version > row.version)
                {
                    count += 1;
                }
            }
        }
        count
    }

    /// The Installed tab: today's list is drawn by `browser.rs`; here the repository rows
    /// (version, origin, Update badge, Roll back, Pin, the handover restore point).
    fn installed_ui(&mut self, ui: &mut egui::Ui) -> Action {
        let mut action = Action::None;
        ui.label(egui::RichText::new("From repositories").strong());
        if self.state.mods.is_empty() {
            ui.label(
                egui::RichText::new(
                    "No mod was installed from a repository yet. Browse installs one; a mod \
                     imported by hand is listed as installed locally.",
                )
                .small()
                .weak(),
            );
        }
        let rows = self.state.mods.clone();
        for row in &rows {
            let newer = self
                .indexes
                .iter()
                .find_map(|index| index.mod_by_id(&row.id))
                .and_then(|entry| entry.latest())
                .map(|release| release.version)
                .filter(|version| *version > row.version);
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(format!("{} {}", row.id, row.version)).strong());
                ui.label(egui::RichText::new(row.origin.as_str()).small().weak());
                if let Some(repo) = &row.repo {
                    ui.label(egui::RichText::new(&repo.id).small().weak());
                }
                if row.pinned {
                    ui.label(egui::RichText::new("pinned").small());
                }
                if let Some(version) = newer {
                    if ui.small_button(format!("Update to {version}")).clicked() {
                        action = Action::Install(row.id.clone());
                    }
                }
                if row.previous.is_some() && ui.small_button("Roll back").clicked() {
                    action = Action::Rollback(row.id.clone());
                }
                let pin = if row.pinned { "Unpin" } else { "Pin" };
                if ui.small_button(pin).clicked() {
                    action = Action::Pin(row.id.clone(), !row.pinned);
                }
                if ui.small_button("Remove").clicked() {
                    action = Action::Remove(row.id.clone());
                }
            });
        }
        if self.handover.has_restore_point(&self.layout()) {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("A mod list from a LAN host was applied.");
                if ui.button("Restore my previous mods").clicked() {
                    action = Action::RestoreProfile;
                }
            });
        }
        action
    }

    /// The Updates tab: newer compatible releases, Update all, pinned listed as pinned.
    fn updates_ui(&mut self, ui: &mut egui::Ui) -> Action {
        let mut action = Action::None;
        let mut any = false;
        for index in &self.indexes {
            for entry in &index.mods {
                let Some(row) = self.state.get(&entry.id) else {
                    continue;
                };
                let newer = entry
                    .latest()
                    .filter(|release| release.version > row.version);
                if row.pinned {
                    if newer.is_some() {
                        ui.label(
                            egui::RichText::new(format!(
                                "{} {} - pinned, no update offered",
                                entry.name, row.version
                            ))
                            .small()
                            .weak(),
                        );
                    }
                    continue;
                }
                let Some(release) = newer else {
                    continue;
                };
                any = true;
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(&entry.name).strong());
                    ui.label(egui::RichText::new(format!(
                        "{} -> {}",
                        row.version, release.version
                    )));
                    if ui.small_button("Update").clicked() {
                        action = Action::Install(entry.id.clone());
                    }
                });
            }
        }
        if !any {
            ui.label("Every installed mod is up to date.");
        } else if ui.button("Update all").clicked() {
            action = Action::UpdateAll;
        }
        action
    }

    /// Carry one action out and return the one the window must still do (the launcher's
    /// Start game / Join now).
    fn take(&mut self, action: Option<Action>) -> Option<Action> {
        let action = action?;
        match action {
            Action::None => None,

            Action::Open(id) => {
                self.details.open(id);
                None
            }
            Action::Install(id) => {
                self.start_install(id, false);
                None
            }
            Action::UpdateAll => {
                let ids: Vec<String> = self.state.mods.iter().map(|row| row.id.clone()).collect();
                if let Some(id) = ids.first() {
                    self.start_install(id.clone(), true);
                }
                None
            }
            Action::Remove(id) => {
                self.start_remove(&id);
                None
            }
            Action::Rollback(id) => {
                let root = self.location.clone();
                self.start_task(Box::new(move |_root| {
                    let line = install::rollback(&root, &id);
                    Net::Applied(line)
                }));
                None
            }
            Action::Pin(id, pinned) => {
                let root = self.location.clone();
                self.line = match install::set_pinned(&root, &id, pinned) {
                    Ok(()) => format!(
                        "{id} is {}",
                        if pinned { "pinned" } else { "no longer pinned" }
                    ),
                    Err(e) => format!("could not pin {id}: {e}"),
                };
                self.reload_state();
                None
            }
            Action::RestoreProfile => {
                let layout = self.layout();
                self.line = match handover_flow::RestorePoint::load(&layout) {
                    Ok(Some(point)) => match point.restore(&layout) {
                        Ok(()) => "your previous mods are restored".to_string(),
                        Err(e) => format!("could not restore: {e}"),
                    },
                    Ok(None) => "there is no restore point".to_string(),
                    Err(e) => format!("could not read the restore point: {e}"),
                };
                self.reload_state();
                None
            }
            Action::Refresh => {
                self.start_refresh();
                None
            }
            Action::AddRepo { url, fingerprint } => {
                self.add_repo(&url, &fingerprint);
                None
            }
            Action::RemoveRepo(id) => {
                self.trust.remove_repo(&id);
                let root = self.location.clone();
                self.line = match self.trust.save(&root) {
                    Ok(()) => format!("{id} removed"),
                    Err(e) => format!("could not save the repositories: {e}"),
                };
                self.reload_indexes();
                self.sources.load(&RepoLayout::new(&root), &self.trust);
                None
            }
            Action::EnableRepo(id, on) => {
                if let Some(repo) = self.trust.repo_mut(&id) {
                    repo.enabled = on;
                }
                let root = self.location.clone();
                let _ = self.trust.save(&root);
                self.sources.load(&RepoLayout::new(&root), &self.trust);
                None
            }
            Action::Online(on) => {
                self.trust.online_browsing = on;
                let root = self.location.clone();
                let _ = self.trust.save(&root);
                self.sources.load(&RepoLayout::new(&root), &self.trust);
                None
            }
            Action::AcceptPlan => {
                self.start_accept();
                None
            }
            Action::CancelPlan => {
                self.plan.clear();
                None
            }

            Action::ClearCache => {
                let layout = self.layout();
                let referenced: BTreeSet<String> = self
                    .state
                    .mods
                    .iter()
                    .map(|row| row.sha256.clone())
                    .collect();
                self.line = match cache::gc(
                    &layout.cache_dir(),
                    cache::default_budget(),
                    &referenced,
                    sf_install::unix_now(),
                ) {
                    Ok(report) => format!(
                        "cache cleaned: {} file(s), {} bytes removed",
                        report.removed.len(),
                        report.bytes_after
                    ),
                    Err(e) => format!("could not clean the cache: {e}"),
                };
                self.sources.cache_bytes = sources::dir_bytes(&layout.cache_dir());
                None
            }
            Action::ExportBundle(dir) => {
                let layout = self.layout();
                let ids: Vec<String> = self.state.mods.iter().map(|row| row.id.clone()).collect();
                self.line =
                    match cache::export_bundle(&dir, &layout.cache_dir(), &self.indexes, &ids) {
                        Ok(bundle) => format!(
                            "{} mod(s) exported to {}",
                            bundle.blobs.len(),
                            dir.display()
                        ),
                        Err(e) => format!("could not export: {e}"),
                    };
                None
            }
            Action::ImportBundle(dir) => {
                let layout = self.layout();
                self.line = match cache::import_bundle(&dir, &layout.cache_dir()) {
                    Ok(imported) => {
                        format!("{} mod(s) imported into the cache", imported.blobs.len())
                    }
                    Err(e) => format!("could not import: {e}"),
                };
                None
            }
            Action::InstallFile(path) => {
                self.install_file(&path);
                None
            }
            Action::UseHandoverAnyway => {
                self.handover.use_anyway();
                None
            }
            Action::AddHostRepo(repo) => {
                self.add_repo(&repo.url, &repo.root_fingerprint);
                self.handover.repo_added(&repo.id);
                None
            }
            Action::FixHandoverAnyway => {
                self.handover.fix_anyway();
                self.start_handover();
                None
            }
            Action::AcceptHandover => {
                self.start_handover();
                None
            }
            Action::RestartNow => {
                self.start_restart();
                None
            }
            // The window starts the game and the join: it owns the launcher.
            other @ (Action::StartGame | Action::JoinNow) => {
                self.launch = Some(other);
                None
            }
        }
    }

    /// Install one package from a file (the Sources page's Install from file): a verified
    /// package into `mods/`, adopted by the state when the index knows its hash.
    fn install_file(&mut self, path: &Path) {
        let layout = self.layout();
        let verified = match sf_mod::package::verify(path) {
            Ok(package) => package,
            Err(e) => {
                self.line = format!("{} is not a valid package: {e}", path.display());
                return;
            }
        };
        let id = verified.manifest.id.clone();
        if id.is_empty() {
            self.line = format!("{} has no manifest id", path.display());
            return;
        }
        let sha = sf_modrepo::text::sha256_file(path).unwrap_or_default();
        let dest = layout.package_path(&id);
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        self.line = match std::fs::copy(path, &dest) {
            Ok(_) => {
                let mut list = self.list.clone();
                if !list.entries.iter().any(|entry| entry.id == id) {
                    list.entries.push(sf_mod::LoadEntry {
                        id: id.clone(),
                        path: format!("mods/{id}.ofpak"),
                        enabled: true,
                    });
                }
                let _ = list.write_atomic(&self.location);
                self.reload_state();
                format!("{id} installed from {} ({sha})", path.display())
            }
            Err(e) => format!("could not copy {}: {e}", path.display()),
        };
    }

    /// Add a repository the player named (URL + root fingerprint, both typed: nothing is
    /// added silently, N1).
    fn add_repo(&mut self, url: &str, fingerprint: &str) {
        let url = url.trim();
        let fingerprint = fingerprint.trim().to_ascii_lowercase();
        if !sf_modrepo::text::is_repo_url(url) {
            self.error = format!("{url:?} is not an https:// URL");
            return;
        }
        if !sf_modrepo::text::is_lower_hex(&fingerprint, 64) {
            self.error =
                "the root fingerprint is 64 hex characters (the repository publishes it)".into();
            return;
        }
        let id = sf_modrepo::text::sha256_hex(url.as_bytes())
            .get(..16)
            .unwrap_or_default()
            .to_string();
        let repo = sf_modrepo::trust::TrustedRepo {
            id: id.clone(),
            name: None,
            url: url.to_string(),
            mirrors: Vec::new(),
            root_fingerprint: fingerprint,
            enabled: true,
            last_serial: 0,
            revoked_serial: 0,
            last_refresh: None,
            author_pins: Vec::new(),
        };
        self.line = match self.trust.add_repo(repo) {
            Ok(()) => match self.trust.save(&self.location) {
                Ok(()) => format!("repository added: {url}"),
                Err(e) => format!("could not save the repositories: {e}"),
            },
            Err(e) => format!("could not add the repository: {e}"),
        };
        self.sources.load(&self.layout(), &self.trust);
        self.start_refresh();
    }

    /// Ask every enabled repository for its index (in a worker: the window keeps drawing).
    fn start_refresh(&mut self) {
        if self.net.is_some() {
            return;
        }
        if !self.trust.online_browsing {
            self.line = "online mod browsing is off (Sources turns it on)".to_string();
            return;
        }
        let ids: Vec<String> = self
            .trust
            .repositories
            .iter()
            .filter(|repo| repo.enabled)
            .map(|repo| repo.id.clone())
            .collect();
        if ids.is_empty() {
            self.line = "no repository is enabled".to_string();
            return;
        }
        let root = self.location.clone();
        let mut trust = self.trust.clone();
        let policy = self.policy();
        let (tx, rx) = channel();
        self.net = Some(rx);
        self.line = "refreshing...".to_string();
        let today = sf_modrepo::text::today();
        let now = sf_install::unix_now();
        std::thread::spawn(move || {
            let layout = RepoLayout::new(&root);
            let fetch = UreqFetch::with_policy(policy);
            let mut results = Vec::new();
            for id in ids {
                // A mirror may drop one connection; a retry is safe (a failed refresh
                // changes nothing) and covers it.
                let mut result = refresh::refresh(&fetch, &layout, &mut trust, &id, today, now);
                if result.is_err() {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    result = refresh::refresh(&fetch, &layout, &mut trust, &id, today, now);
                }
                results.push((id, result));
            }
            let _ = trust.save(&root);
            let _ = tx.send(Net::Refreshed(results));
        });
    }

    /// A short background task that reports one line.
    fn start_task(&mut self, task: Box<dyn FnOnce(PathBuf) -> Net + Send>) {
        if self.net.is_some() {
            return;
        }
        let root = self.location.clone();
        let (tx, rx) = channel();
        self.net = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(task(root));
        });
    }

    /// Resolve and download one mod (or every update when `all`), then prepare its plan.
    fn start_install(&mut self, id: String, all: bool) {
        if self.net.is_some() {
            return;
        }
        let root = self.location.clone();
        let indexes = self.indexes.clone();
        let index_ids = self.index_ids.clone();
        let state = self.state.clone();
        let list = self.list.clone();
        let trust = self.trust.clone();
        let policy = self.policy();
        let setup_version =
            sf_mod::ModVersion::parse(env!("CARGO_PKG_VERSION")).unwrap_or_default();
        let (tx, rx) = channel();
        self.net = Some(rx);
        self.progress.begin(if all {
            "every update".to_string()
        } else {
            id.clone()
        });
        self.line = format!("resolving {id}...");
        let game_running = self.game_running();
        std::thread::spawn(move || {
            let request = if all {
                resolve::ResolveRequest {
                    update: state.mods.iter().map(|row| row.id.clone()).collect(),
                    ..resolve::ResolveRequest::default()
                }
            } else {
                resolve::ResolveRequest {
                    install: vec![id.clone()],
                    ..resolve::ResolveRequest::default()
                }
            };
            let resolver = resolve::Resolver {
                indexes: &indexes,
                setup_version,
                installed: &state,
                current: &list,
                mount_root: None,
            };
            let outcome = match resolver.resolve(&request) {
                Ok(outcome) => outcome,
                Err(dead) => {
                    let _ = tx.send(Net::Planned(Box::new(Err(dead.report()))));
                    return;
                }
            };
            let layout = RepoLayout::new(&root);
            let fetch = UreqFetch::with_policy(policy);
            let cancel = CancelToken::new();
            let mut steps: Vec<InstallStep> = Vec::new();
            let mut total = 0u64;
            let mut new_keys: Vec<String> = Vec::new();
            for picked in &outcome.selected {
                let progress_tx = tx.clone();
                let picked_id = picked.id.clone();
                let mut progress = move |p: DownloadProgress| {
                    let _ = progress_tx.send(Net::Bytes {
                        id: picked_id.clone(),
                        done: p.done,
                        total: p.total,
                    });
                };
                let mut attempt = download_release(
                    &fetch,
                    &picked.release,
                    &layout.cache_dir(),
                    &cancel,
                    &mut progress,
                );
                if attempt.is_err() {
                    // The verified part stays: one retry resumes it.
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    attempt = download_release(
                        &fetch,
                        &picked.release,
                        &layout.cache_dir(),
                        &cancel,
                        &mut progress,
                    );
                }
                if let Err(e) = attempt {
                    let _ = tx.send(Net::Planned(Box::new(Err(format!("{}: {e}", picked.id)))));
                    return;
                }
                total = total.saturating_add(picked.release.size);
                let hot = local_hot(&layout, &picked.id, &picked.release.sha256, &list);
                if let Some(key) = &picked.author_key {
                    if !new_keys.contains(key) {
                        new_keys.push(key.clone());
                    }
                }
                steps.push(InstallStep {
                    id: picked.id.clone(),
                    release: picked.release.clone(),
                    repo: trust
                        .repo(&picked.repo_id)
                        .filter(|repo| sf_modrepo::text::is_https_url(&repo.url))
                        .map(|repo| repo.repo_ref()),
                    author_key: picked.author_key.clone(),
                    hot,
                });
            }
            let prepared = install::prepare(
                &outcome.ops,
                &steps,
                outcome.new_list.clone(),
                &state,
                sf_install::unix_now(),
            );
            match prepared {
                Ok((apply_plan, pending)) => {
                    let hot = !steps.is_empty() && steps.iter().all(|step| step.hot);
                    let mode = install::decide_apply_mode(game_running, hot);
                    let rows: Vec<PlanRow> = steps
                        .iter()
                        .map(|step| PlanRow {
                            op: outcome
                                .ops
                                .iter()
                                .find(|op| op.id == step.id)
                                .map(|op| op.op.as_str().to_string())
                                .unwrap_or_else(|| "install".to_string()),
                            id: step.id.clone(),
                            version: step.release.version.to_string(),
                            size: step.release.size,
                            hot: step.hot,
                        })
                        .collect();
                    let mut warnings = outcome.warnings.clone();
                    if !index_ids.is_empty() {
                        warnings.push(format!("from {}", index_ids.join(", ")));
                    }
                    let ready = PlanReady {
                        id: id.clone(),
                        rows,
                        warnings,
                        mode,
                        total,
                        new_keys,
                        apply_plan,
                        pending,
                        handover: false,
                    };
                    let _ = tx.send(Net::Planned(Box::new(Ok(ready))));
                }
                Err(e) => {
                    let _ = tx.send(Net::Planned(Box::new(Err(e))));
                }
            }
        });
    }

    /// Build the handover's exact plan, download it and apply it (the game has quit).
    fn start_handover(&mut self) {
        if self.net.is_some() {
            return;
        }
        let Some(handover) = self.handover.list().cloned() else {
            return;
        };
        let root = self.location.clone();
        let indexes = self.indexes.clone();
        let state = self.state.clone();
        let list = self.list.clone();
        let trust = self.trust.clone();
        let policy = self.policy();
        let (tx, rx) = channel();
        self.net = Some(rx);
        self.progress.begin("the host's mods".to_string());
        self.line = "building the handover plan...".to_string();
        std::thread::spawn(move || {
            let layout = RepoLayout::new(&root);
            let plan = resolve::plan_handover(&handover, &indexes, &list, &state);
            let fetch = UreqFetch::with_policy(policy);
            let cancel = CancelToken::new();
            let mut steps: Vec<InstallStep> = Vec::new();
            for picked in &plan.selected {
                let progress_tx = tx.clone();
                let picked_id = picked.id.clone();
                let mut progress = move |p: DownloadProgress| {
                    let _ = progress_tx.send(Net::Bytes {
                        id: picked_id.clone(),
                        done: p.done,
                        total: p.total,
                    });
                };
                let mut attempt = download_release(
                    &fetch,
                    &picked.release,
                    &layout.cache_dir(),
                    &cancel,
                    &mut progress,
                );
                if attempt.is_err() {
                    // The verified part stays: one retry resumes it.
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    attempt = download_release(
                        &fetch,
                        &picked.release,
                        &layout.cache_dir(),
                        &cancel,
                        &mut progress,
                    );
                }
                if let Err(e) = attempt {
                    let _ = tx.send(Net::Planned(Box::new(Err(format!("{}: {e}", picked.id)))));
                    return;
                }
                steps.push(InstallStep {
                    id: picked.id.clone(),
                    release: picked.release.clone(),
                    repo: trust
                        .repo(&picked.repo_id)
                        .filter(|repo| sf_modrepo::text::is_https_url(&repo.url))
                        .map(|repo| repo.repo_ref()),
                    author_key: picked.author_key.clone(),
                    hot: false,
                });
            }
            // The restore point first (N2).
            match handover_flow::RestorePoint::capture(&layout, &handover, sf_install::unix_now())
                .and_then(|point| point.save(&layout))
            {
                Ok(()) => {}
                Err(e) => {
                    let _ = tx.send(Net::Planned(Box::new(Err(format!(
                        "could not save the restore point: {e}"
                    )))));
                    return;
                }
            }
            match install::prepare(
                &plan.ops,
                &steps,
                plan.new_list.clone(),
                &state,
                sf_install::unix_now(),
            ) {
                Ok((apply_plan, pending)) => {
                    let rows: Vec<PlanRow> = plan
                        .selected
                        .iter()
                        .map(|selected| PlanRow {
                            op: "install".to_string(),
                            id: selected.id.clone(),
                            version: selected.release.version.to_string(),
                            size: selected.release.size,
                            hot: false,
                        })
                        .collect();
                    let ready = PlanReady {
                        id: "handover".to_string(),
                        rows,
                        warnings: Vec::new(),
                        mode: ApplyMode::Now,
                        total: 0,
                        new_keys: Vec::new(),
                        apply_plan,
                        pending,
                        handover: true,
                    };
                    let _ = tx.send(Net::Planned(Box::new(Ok(ready))));
                }
                Err(e) => {
                    let _ = tx.send(Net::Planned(Box::new(Err(e))));
                }
            }
        });
    }

    /// Accept the plan page's plan: apply it now (no game, or hot) or write the marker and
    /// the stored plan and wait for the restart.
    fn start_accept(&mut self) {
        if self.net.is_some() {
            return;
        }
        let Some(ready) = self.plan.ready_plan() else {
            return;
        };
        let root = self.location.clone();
        let mode = ready.mode;
        let pending = ready.pending.clone();
        let plan = ready.apply_plan;
        // The pending marker's serial is written with the plan either way; an immediate
        // apply clears it again.
        if let Err(e) = PendingApply::write_atomic(&root, &pending) {
            self.error = format!("could not write the apply marker: {e}");
            return;
        }
        if mode == ApplyMode::Prepared {
            match apply::save_plan(&root, &plan) {
                Ok(_) => {
                    self.line = "ready - applies when the game restarts (Restart now, or Later)"
                        .to_string();
                    self.done = Some(Done {
                        restart: true,
                        line: "Ready - applies when the game restarts".to_string(),
                    });
                }
                Err(e) => self.error = format!("could not store the plan: {e}"),
            }
            self.plan.clear();
            return;
        }
        let (tx, rx) = channel();
        self.net = Some(rx);
        self.progress.begin("the plan".to_string());
        std::thread::spawn(move || {
            let result = install::apply(&root, plan);
            match result {
                Ok(report) => {
                    let _ = PendingApply::delete(&root);
                    let _ = tx.send(Net::Applied(Ok(format!(
                        "applied ({} undone step(s) of an interrupted change)",
                        report.undone_steps
                    ))));
                }
                Err(e) => {
                    let _ = tx.send(Net::Applied(Err(e)));
                }
            }
        });
        self.plan.clear();
    }

    /// Remove one mod: a transaction taking its package to the rollback slot.
    fn start_remove(&mut self, id: &str) {
        let id = id.to_string();
        let root = self.location.clone();
        let mut state = self.state.clone();
        let mut list = self.list.clone();
        let row = state.get(&id).cloned();
        list.entries.retain(|entry| entry.id != id);
        state.remove(&id);
        state.serial = state.serial.saturating_add(1);
        let plan = sf_mod::ApplyPlan {
            ops: vec![sf_mod::TxnOp {
                op: sf_mod::TxnOpKind::Remove,
                id: id.to_string(),
                from_sha256: row.as_ref().map(|row| row.sha256.clone()),
                to_sha256: None,
            }],
            new_list: list,
            new_state: state,
        };
        let (tx, rx) = channel();
        self.net = Some(rx);
        self.progress.begin(id.to_string());
        std::thread::spawn(move || {
            let result = sf_mod::txn::apply(&root, &plan)
                .map(|_| format!("{id} removed"))
                .map_err(|e| e.to_string());
            let _ = tx.send(Net::Applied(result));
        });
    }

    /// Restart now (N4): write the restart request; the game quits at its main menu.
    fn start_restart(&mut self) {
        let root = self.location.clone();
        match PendingApply::load(&root).ok().flatten() {
            Some(mut pending) => {
                pending.restart = true;
                self.line = match PendingApply::write_atomic(&root, &pending) {
                    Ok(_) => "restart requested - the game quits at its main menu".to_string(),
                    Err(e) => format!("could not write the restart request: {e}"),
                };
            }
            None => self.line = "nothing waits to be applied".to_string(),
        }
    }

    /// Whether a game of this install runs now: the shots' `OPENFORCE_GAME_RUNNING=1` test
    /// override (the window adds the launcher's process check).
    pub fn game_running(&self) -> bool {
        std::env::var("OPENFORCE_GAME_RUNNING").is_ok_and(|v| v.trim() == "1")
    }

    /// Take what the workers reported.
    pub fn poll(&mut self) {
        self.tick_block();
        let mut messages = Vec::new();
        if let Some(rx) = &self.net {
            while let Ok(message) = rx.try_recv() {
                messages.push(message);
            }
        }
        for message in messages {
            match message {
                Net::Refreshed(results) => {
                    self.net = None;
                    let mut ok = 0;
                    let mut failed = Vec::new();
                    for (id, result) in results {
                        match result {
                            Ok(outcome) => {
                                ok += 1;
                                let mut said = outcome.warnings.clone();
                                said.extend(outcome.notes.iter().cloned());
                                if !said.is_empty() {
                                    self.line = format!("{id}: {}", said.join("; "));
                                }
                            }
                            Err(e) => failed.push(format!("{id}: {e}")),
                        }
                    }
                    self.offline = ok == 0 && !failed.is_empty();
                    if failed.is_empty() {
                        self.line = format!("{ok} repository(ies) refreshed");
                    } else {
                        self.error = failed.join("; ");
                        self.line = "showing the cached copy".to_string();
                    }
                    // The worker saved the trust store (serials, last refresh): read it back.
                    self.trust = TrustStore::load(&self.location).unwrap_or_default();
                    self.reload_indexes();
                    self.sources.load(&self.layout(), &self.trust);
                    self.browse.reloaded();
                }
                Net::Bytes { id, done, total } => {
                    self.progress.bytes(&id, done, total);
                }
                Net::Planned(result) => {
                    self.net = None;
                    match *result {
                        Ok(ready) => {
                            self.progress.verified(&ready.id);
                            let mode = ready.mode;
                            self.plan.show(PlanData {
                                rows: ready.rows,
                                warnings: ready.warnings,
                                mode,
                                total: ready.total,
                                disk_after: None,
                                new_keys: ready.new_keys,
                                apply_plan: ready.apply_plan,
                                pending: ready.pending,
                            });
                            self.line = if ready.handover {
                                "the host's mods are ready to install".to_string()
                            } else {
                                format!("{} is ready - check the plan", ready.id)
                            };
                            if mode == ApplyMode::Prepared {
                                self.line.push_str(" (restart needed)");
                            }
                        }
                        Err(e) => {
                            self.error = e.clone();
                            self.plan.refuse(e.clone());
                            self.progress.failed(&e);
                        }
                    }
                }
                Net::Applied(result) => {
                    self.net = None;
                    self.progress.end();
                    match result {
                        Ok(line) => {
                            self.progress.applied();
                            self.line = line.clone();
                            self.done = Some(Done {
                                restart: false,
                                line,
                            });
                            self.plan.clear();
                            self.reload_state();
                            if self.handover.open() {
                                self.handover.applied = true;
                                // The list is used: delete it (the file passed on the command
                                // line and the one in `.repo/`).
                                if let Some(path) = self.handover.source().map(Path::to_path_buf) {
                                    let _ = std::fs::remove_file(path);
                                }
                                let _ = sf_mod::Handover::delete(&self.location);
                            }
                        }
                        Err(e) => {
                            self.error = e.clone();
                            self.progress.failed(&e);
                        }
                    }
                }
            }
        }
        self.apply.poll(&self.location);
    }
}

/// Classify an install of `id` for the running game: the manifest's kind and the package's
/// own file list, so the answer is the game's, not the index's hint (MODREPO-01-132).
fn local_hot(layout: &RepoLayout, id: &str, sha256: &str, list: &LoadList) -> bool {
    let package = layout.cache_dir().join(format!("{sha256}.ofpak"));
    let files = match ModFiles::open(&package) {
        Ok(files) => files,
        Err(_) => return false,
    };
    let manifest = files.manifest().ok().flatten();
    let all = files.all_files().unwrap_or_default();
    let candidate = HotCandidate {
        id: id.to_string(),
        kind: manifest.as_ref().map(|m| m.kind).unwrap_or_default(),
        files: all,
        depends: manifest
            .as_ref()
            .map(|m| m.depends.iter().map(|d| d.id.clone()).collect())
            .unwrap_or_default(),
    };
    // The paths the mounted mods already serve; the base game's own list is the game
    // mount's job (it classifies again with the full context).
    let mut existing_paths = Vec::new();
    for entry in list.entries.iter().filter(|entry| entry.enabled) {
        if let Ok(files) = ModFiles::open(&layout.package_path(&entry.id)) {
            existing_paths.extend(files.all_files().unwrap_or_default());
        }
    }
    let context = HotContext {
        mounted_ids: list
            .entries
            .iter()
            .filter(|entry| entry.enabled)
            .map(|entry| entry.id.clone())
            .collect(),
        existing_paths,
        lan_active: false,
    };
    matches!(
        sf_mod::apply::classify(
            &[sf_mod::TxnOp {
                op: sf_mod::TxnOpKind::Install,
                id: id.to_string(),
                from_sha256: None,
                to_sha256: Some(sha256.to_string()),
            }],
            &[candidate],
            &context,
        ),
        HotVerdict::Hot
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_tab_row_grows_a_handover_tab_only_when_one_is_open() {
        assert_eq!(
            Tab::row(false),
            vec![Tab::Installed, Tab::Browse, Tab::Updates, Tab::Sources]
        );
        assert_eq!(Tab::row(true).last(), Some(&Tab::Handover));
        assert_eq!(Tab::Updates.label(0), "Updates");
        assert_eq!(Tab::Updates.label(2), "Updates (2)");
        assert_eq!(Tab::parse("browse"), Some(Tab::Browse));
        assert_eq!(Tab::parse("everything"), None);
    }

    #[test]
    fn the_setup_shot_fixture_index_lists_its_mods() {
        // The runner's fixture is under target/; skip when it was never built.
        let path = std::path::Path::new("../../target/setup-shots/fixture/index.json");
        if !path.is_file() {
            return;
        }
        let bytes = std::fs::read(path).unwrap();
        let parsed = sf_modrepo::index::IndexDoc::parse(&bytes).unwrap();
        assert_eq!(parsed.value.mods.len(), 3, "notes: {:?}", parsed.notes);
    }

    #[test]
    fn a_filter_text_fills_the_browse_filters() {
        let mut repo = Repo::new();
        repo.browse.apply_filter_text("kind=campaign");
        assert_eq!(repo.browse.kind.as_deref(), Some("campaign"));
        repo.browse.apply_filter_text("tag=map");
        assert_eq!(repo.browse.tag.as_deref(), Some("map"));
        repo.browse.apply_filter_text("compatible");
        assert!(repo.browse.compatible_only);
        repo.browse.apply_filter_text("not-installed");
        assert!(repo.browse.not_installed);
    }
}

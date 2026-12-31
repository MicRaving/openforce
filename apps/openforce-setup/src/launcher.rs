// SPDX-License-Identifier: GPL-3.0-or-later
//! The launcher: the part of `openforce-setup` that starts the game and applies updates.
//!
//! Owner decision (2026-11-28): the setup programme is the launcher. Owner decision
//! (2026-11-29): it has no screen of its own - the window opens on the setup page, where a ready
//! install has an ordinary Play button (it starts `openforce.exe` and waits), Update asks the
//! feed, Open folder shows the install, and a pending program update is shown under the header
//! and applied once no game or editor of this install runs (on start, or when Play's game
//! exits).
//!
//! The two update rules are the owner's of the same day:
//!
//! * **program updates install automatically by default.** The marker the game's background
//!   check wrote (`updates/pending.json`) is downloaded, checked and applied after the game
//!   quits, with no prompt. The checkbox 'Install program updates automatically' turns that
//!   off; then the page offers 'Install now' and the detached helper leaves the marker alone.
//! * **stage downloads are manual only.** A release may list the setup stages it changed, with
//!   their sizes; the launcher shows them and fetches none of them by itself. A stage with a URL
//!   can be downloaded by a click into the player's Downloads folder, where the setup's own rows
//!   take it; the rest is the page's own Install.
//!
//! The updater is also the one place a write can be refused (a folder under `Program Files`
//! without rights): the page says so and offers 'Restart as administrator'; the game never
//! elevates.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use std::sync::Arc;

use crate::update::{self, Apply, Http, UreqHttp};

/// What the missing-programs worker reports.
enum FetchMsg {
    Progress(u64, u64),
    Say(String),
    Done(Result<crate::missing::Fetched, String>),
}

/// What an apply worker reports.
enum ApplyMsg {
    Progress(u64, u64),
    Done(Result<Apply, String>),
}

/// What a manual stage download reports.
enum StageMsg {
    Progress(u64, u64),
    Done(Result<PathBuf, String>),
}

/// The launcher's state.
pub struct Launcher {
    /// The game the Play button started, until it exits.
    pub playing: Option<Child>,
    /// What the launcher last did (copied into the window's status line).
    pub status: String,
    /// The last failure, shown in the warning colour.
    pub error: String,
    /// The folder the pending marker waits in (`--updates`): the install unless the converted
    /// game folder is the older `<install>\gamedata` layout, or the per-user cache
    /// (`SETUP-01-18-2`).
    pub updates: PathBuf,
    /// The marker read from `updates/pending.json` (the same file the game's banner shows).
    pub pending: Option<sf_install::PendingUpdate>,
    /// The owner's setting: install program updates automatically (default on).
    pub automatic: bool,
    /// The install folder can take the update (probed once at start; a read-only install gets the
    /// "Restart as administrator" offer).
    pub writable: bool,
    /// The apply or the download now running.
    applying: Option<Receiver<ApplyMsg>>,
    pub progress: (u64, u64),
    /// A stage download the player asked for (never started by itself).
    stage_download: Option<(String, Receiver<StageMsg>)>,
    stage_progress: (u64, u64),
    /// The last finished stage download, in words.
    pub stage_line: String,
    /// The launcher replaced its programs: start the new launcher.
    restart: bool,
    /// `--apply-now`: the elevated launcher applies at once.
    apply_on_open: bool,
    /// The tag this session already tried to install by itself (one attempt per marker, so a
    /// failure cannot loop; the Install-now button stays).
    auto_tried: Option<String>,
    /// The marker was read at this time.
    read_at: Option<Instant>,
    /// The release feed the missing-programs fetch reads; `None`: the fetch is off (a test, a
    /// capture, a headless run).
    fetch_feed: Option<String>,
    /// The folder the fetch already looked at (one attempt per folder; a setup run or the Retry
    /// button clears it).
    fetch_tried: Option<PathBuf>,
    fetching: Option<Receiver<FetchMsg>>,
    fetch_progress: (u64, u64),
    /// What the fetch says on the page (the "downloading ..." and the result line).
    pub fetch_line: String,
    /// The fetch's failure, with a Retry and the release page on the page.
    pub fetch_error: String,
    /// Lines for the setup's log, taken by the window.
    pub fetch_notes: Vec<String>,
    /// The network the fetch uses (a test puts a fake here).
    http: Arc<dyn Http + Send + Sync>,
    /// The folder the setup runs from, when a test pins it (None: the real one).
    #[cfg(test)]
    here: Option<Option<PathBuf>>,
}

impl Launcher {
    /// The launcher's state for the install in `install` and the marker folder `updates` (the
    /// same folder for a current install). `apply_on_open` is the elevated path (`--apply-now`).
    pub fn new(install: &Path, updates: &Path, apply_on_open: bool) -> Launcher {
        Launcher {
            playing: None,
            status: String::new(),
            error: String::new(),
            updates: updates.to_path_buf(),
            pending: sf_install::read_pending(updates),
            automatic: update::automatic(install),
            writable: sf_install::writable_dir(&sf_install::programs_dir(install)),
            applying: None,
            progress: (0, 0),
            stage_download: None,
            stage_progress: (0, 0),
            stage_line: String::new(),
            restart: false,
            apply_on_open,
            auto_tried: None,
            read_at: None,
            fetch_feed: None,
            fetch_tried: None,
            fetching: None,
            fetch_progress: (0, 0),
            fetch_line: String::new(),
            fetch_error: String::new(),
            fetch_notes: Vec::new(),
            http: Arc::new(UreqHttp),
            #[cfg(test)]
            here: None,
        }
    }

    /// Turn the missing-programs fetch on: from now on a folder without the game or the editor
    /// gets them from the release `feed` names (the setup's own version first).
    pub fn enable_fetch(&mut self, feed: String) {
        self.fetch_feed = Some(feed);
    }

    /// A test's fake network.
    #[cfg(test)]
    pub(crate) fn set_http(&mut self, http: Arc<dyn Http + Send + Sync>) {
        self.http = http;
    }

    /// A test pins the folder the setup runs from.
    #[cfg(test)]
    pub(crate) fn set_here(&mut self, here: Option<PathBuf>) {
        self.here = Some(here);
    }

    /// Whether the missing programs are being downloaded now.
    pub fn fetching(&self) -> bool {
        self.fetching.is_some()
    }

    /// The Retry button: forget that the folder was tried and the failure with it.
    pub fn retry_fetch(&mut self) {
        self.fetch_tried = None;
        self.fetch_error.clear();
    }

    /// The launcher replaced its programs: the window must restart into the new one (once).
    pub fn take_restart(&mut self) -> bool {
        std::mem::take(&mut self.restart)
    }

    /// Whether a program update is being applied now.
    pub fn applying(&self) -> bool {
        self.applying.is_some()
    }

    /// Whether a worker (the apply, a stage download) is running.
    pub fn busy(&self) -> bool {
        self.applying.is_some() || self.stage_download.is_some() || self.fetching.is_some()
    }

    /// The stage whose download is running, if one is.
    pub fn stage_downloading(&self) -> Option<&str> {
        self.stage_download.as_ref().map(|(name, _)| name.as_str())
    }

    /// The fraction the running worker reached (0 when none runs or the total is unknown).
    pub fn progress_fraction(&self) -> f32 {
        let (done, total) = if self.fetching.is_some() {
            self.fetch_progress
        } else if self.stage_download.is_some() {
            self.stage_progress
        } else {
            self.progress
        };
        if total == 0 {
            0.0
        } else {
            (done as f64 / total as f64) as f32
        }
    }

    /// Read the marker again (cheap; twice a second at most).
    pub fn refresh_pending(&mut self) {
        if self
            .read_at
            .is_some_and(|at| at.elapsed() < Duration::from_millis(500))
        {
            return;
        }
        self.read_at = Some(Instant::now());
        let next = sf_install::read_pending(&self.updates);
        if next.as_ref().map(|p| (&p.tag, &p.error))
            != self.pending.as_ref().map(|p| (&p.tag, &p.error))
        {
            self.pending = next;
        }
    }

    /// The Play button: start the game and keep the launcher waiting for it.
    pub fn play(&mut self, root: &Path) {
        if self.playing.is_some() {
            return;
        }
        let game = game_path(root, sf_install::exe_dir().as_deref());
        if !game.is_file() {
            self.error = format!("{} is missing", game.display());
            return;
        }
        match std::process::Command::new(&game)
            .current_dir(sf_install::programs_dir(root))
            .spawn()
        {
            Ok(child) => {
                self.playing = Some(child);
                self.status = "OpenForce is running".to_string();
                self.error.clear();
            }
            Err(e) => self.error = format!("could not start {}: {e}", game.display()),
        }
    }

    /// Start the game with the join argument (the handover's relaunch into the lobby).
    pub fn join(&mut self, root: &Path, address: &str) {
        if self.playing.is_some() {
            self.error = "the game is already running".to_string();
            return;
        }
        if address.trim().is_empty() {
            self.play(root);
            return;
        }
        let game = game_path(root, sf_install::exe_dir().as_deref());
        if !game.is_file() {
            self.error = format!("{} is missing", game.display());
            return;
        }
        match std::process::Command::new(&game)
            .arg("--join-lan")
            .arg(address.trim())
            .current_dir(sf_install::programs_dir(root))
            .spawn()
        {
            Ok(child) => {
                self.playing = Some(child);
                self.status = format!("OpenForce is running, joining {address}");
                self.error.clear();
            }
            Err(e) => self.error = format!("could not start {}: {e}", game.display()),
        }
    }

    /// Take what the game and the workers reported. Called once per frame. `install_running` is
    /// whether a setup run (an install or an import) is under way: the automatic apply waits for
    /// it, because the apply replaces the setup's own programmes and the setup would restart
    /// mid-run.
    pub fn poll(&mut self, root: &Path, install_running: bool) {
        if let Some(child) = self.playing.as_mut() {
            match child.try_wait() {
                Ok(Some(_)) => {
                    self.playing = None;
                    self.status = "OpenForce has closed".to_string();
                    self.read_at = None;
                    self.refresh_pending();
                    // The game's exit is the moment the owner's rule applies the update.
                    if self.pending.is_some() && self.automatic && self.applying.is_none() {
                        self.start_apply(root, false);
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    self.playing = None;
                    self.error = format!("could not wait for OpenForce: {e}");
                }
            }
        }
        self.poll_apply();
        self.poll_stage();
        self.poll_fetch();
        // A setup run copies the programs it has beside itself: look again once it is over.
        if install_running {
            self.fetch_tried = None;
        }
        self.maybe_fetch(root, install_running);
        self.refresh_pending();
        if self.apply_on_open && !self.busy() {
            self.apply_on_open = false;
            self.start_apply(root, true);
        }
        // The automatic apply: a marker the game or this session's check wrote is installed once
        // nothing of this install runs. One attempt per tag (a failure does not loop; the
        // Install-now button stays for the player). A setup run under way waits for its end.
        if !self.busy() && !install_running && self.playing.is_none() && self.automatic {
            if let Some(tag) = self.pending.as_ref().map(|p| p.tag.clone()) {
                if self.auto_tried.as_deref() != Some(tag.as_str())
                    && update::running_from(root).is_empty()
                {
                    self.auto_tried = Some(tag);
                    self.start_apply(root, false);
                }
            }
        }
    }

    fn poll_apply(&mut self) {
        let mut done = None;
        if let Some(rx) = &self.applying {
            while let Ok(message) = rx.try_recv() {
                match message {
                    ApplyMsg::Progress(done, total) => self.progress = (done, total),
                    ApplyMsg::Done(result) => done = Some(result),
                }
            }
        }
        let Some(result) = done else {
            return;
        };
        self.applying = None;
        self.progress = (0, 0);
        match result {
            Ok(Apply::Applied(replaced)) => {
                self.pending = None;
                self.status = format!(
                    "updated: {} - the launcher restarts",
                    replaced.programs.join(", ")
                );
                self.restart = true;
            }
            Ok(Apply::Nothing) => self.status = "no update to install".to_string(),
            Ok(Apply::AutomaticOff) => {
                self.status = "automatic updates are off; press Install now".to_string()
            }
            Ok(Apply::Busy) => {
                self.status = "another updater is running; the update is left alone".to_string()
            }
            Err(e) => self.error = format!("the update did not install: {e}"),
        }
        self.read_at = None;
    }

    /// Start the missing-programs fetch for `root` once per folder: automatically (no question),
    /// never during a setup run, an apply or another download. A platform without a program zip
    /// only says what is missing and where the release is.
    fn maybe_fetch(&mut self, root: &Path, install_running: bool) {
        let Some(feed) = self.fetch_feed.clone() else {
            return;
        };
        if install_running
            || self.busy()
            || self.playing.is_some()
            || self.fetch_tried.as_deref() == Some(root)
            || !sf_install::programs_dir(root).is_dir()
        {
            return;
        }
        self.fetch_tried = Some(root.to_path_buf());
        #[cfg(test)]
        let here = self.here.clone().unwrap_or_else(crate::missing::here);
        #[cfg(not(test))]
        let here = crate::missing::here();
        let version = crate::manifest::SETUP_VERSION;
        if !crate::missing::CAN_FETCH {
            // The package carries its programs and no zip: a missing program is only reported.
            let programs = crate::missing::Needs {
                programs: crate::missing::programs_missing(root, here.as_deref()),
            };
            if !programs.is_empty() {
                self.fetch_line = format!(
                    "{} missing here. This package carries the programs; get them from {}",
                    programs.words(),
                    crate::missing::release_page(version)
                );
                self.fetch_notes.push(self.fetch_line.clone());
            }
            return;
        }
        if crate::missing::needs(root, here.as_deref()).is_empty() {
            self.fetch_line.clear();
            return;
        }
        let root = root.to_path_buf();
        let http = Arc::clone(&self.http);
        let (tx, rx) = channel();
        self.fetching = Some(rx);
        self.fetch_progress = (0, 0);
        self.fetch_error.clear();
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let say_tx = tx.clone();
            let result = crate::missing::fetch_missing(
                &*http,
                &feed,
                version,
                &root,
                here.as_deref(),
                &move |done, total| {
                    let _ = progress_tx.send(FetchMsg::Progress(done, total));
                },
                &move |line| {
                    let _ = say_tx.send(FetchMsg::Say(line.to_string()));
                },
            );
            let _ = tx.send(FetchMsg::Done(result));
        });
    }

    fn poll_fetch(&mut self) {
        let mut done = None;
        if let Some(rx) = &self.fetching {
            while let Ok(message) = rx.try_recv() {
                match message {
                    FetchMsg::Progress(done, total) => self.fetch_progress = (done, total),
                    FetchMsg::Say(line) => {
                        self.fetch_line = line.clone();
                        self.status = line.clone();
                        self.fetch_notes.push(line);
                    }
                    FetchMsg::Done(result) => done = Some(result),
                }
            }
        }
        let Some(result) = done else {
            return;
        };
        self.fetching = None;
        self.fetch_progress = (0, 0);
        match result {
            Ok(fetched) => {
                if fetched.tag.is_empty() {
                    // It came into place meanwhile (a setup run copied it): nothing was fetched.
                    self.fetch_line.clear();
                    return;
                }
                let line = fetched.line();
                self.fetch_line = line.clone();
                self.status = line.clone();
                self.fetch_notes.push(line);
            }
            Err(e) => {
                let line = format!("could not download the missing programs: {e}");
                self.status = line.clone();
                self.fetch_notes.push(line.clone());
                self.fetch_error = line;
            }
        }
    }

    fn poll_stage(&mut self) {
        let mut done = None;
        if let Some((name, rx)) = &self.stage_download {
            let name = name.clone();
            while let Ok(message) = rx.try_recv() {
                match message {
                    StageMsg::Progress(done, total) => self.stage_progress = (done, total),
                    StageMsg::Done(result) => done = Some((name.clone(), result)),
                }
            }
        }
        let Some((name, result)) = done else {
            return;
        };
        self.stage_download = None;
        self.stage_progress = (0, 0);
        self.stage_line = match result {
            Ok(path) => format!(
                "{name}: saved to {} - pick it in its row under Assets, then press Install",
                path.display()
            ),
            Err(e) => format!("{name}: not downloaded: {e}"),
        };
    }

    /// Start the apply on a worker. `force` is the Install-now click (the player's consent, even
    /// with automatic installation off). The programmes are replaced in `root`; the marker is
    /// read and removed where it waits ([`Launcher::updates`]).
    pub fn start_apply(&mut self, root: &Path, force: bool) {
        if self.applying.is_some() {
            return;
        }
        let root = root.to_path_buf();
        let updates = self.updates.clone();
        let (tx, rx) = channel();
        self.applying = Some(rx);
        self.progress = (0, 0);
        self.error.clear();
        self.status = "checking the update...".to_string();
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress = move |done: u64, total: u64| {
                let _ = progress_tx.send(ApplyMsg::Progress(done, total));
            };
            // The current layout passes the same folder twice; the `_in` forms name the marker's
            // folder separately for the install whose converted data lives elsewhere.
            let same = updates == root;
            let result = match (force, same) {
                (true, true) => update::apply_now(&UreqHttp, &root, &progress),
                (false, true) => update::apply_pending(&UreqHttp, &root, &progress),
                (true, false) => update::apply_now_in(&UreqHttp, &root, &updates, &progress),
                (false, false) => update::apply_pending_in(&UreqHttp, &root, &updates, &progress),
            };
            let _ = tx.send(ApplyMsg::Done(result));
        });
    }

    /// Download one stage asset the player clicked. It goes into the Downloads folder as the
    /// file it is; nothing is installed (the setup page's own row does that, when the player asks).
    pub fn start_stage(&mut self, stage: &sf_install::StageAsset) {
        if self.stage_download.is_some() || stage.url.trim().is_empty() {
            return;
        }
        let Some(dir) = crate::hdassets::downloads_dir() else {
            self.stage_line = format!("{}: no Downloads folder to save into", stage.name);
            return;
        };
        let name = stage
            .name
            .rsplit(['/', '\\'])
            .next()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or("openforce-stage")
            .to_string();
        let dest = dir.join(&name);
        let url = stage.url.clone();
        let (tx, rx) = channel();
        self.stage_download = Some((stage.name.clone(), rx));
        self.stage_progress = (0, 0);
        self.stage_line = format!("{}: downloading...", stage.name);
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let result = UreqHttp
                .download(&url, &dest, &move |done, total| {
                    let _ = progress_tx.send(StageMsg::Progress(done, total));
                })
                .map(|_| dest)
                .map_err(|e| e.to_string());
            let _ = tx.send(StageMsg::Done(result));
        });
    }

    /// Persist the automatic-update choice (the game's settings file, one line changed).
    pub fn set_automatic(&mut self, root: &Path, on: bool) {
        self.automatic = on;
        if let Err(e) = update::set_automatic(root, on) {
            self.error = format!("could not save the setting: {e}");
        }
    }

    /// The progress line of the running worker, in words.
    pub fn progress_line(&self) -> Option<String> {
        if !self.busy() {
            return None;
        }
        let (done, total) = if self.fetching.is_some() {
            self.fetch_progress
        } else if self.stage_download.is_some() {
            self.stage_progress
        } else {
            self.progress
        };
        Some(if total > 0 {
            format!(
                "{:.0}% of {:.1} MiB",
                done as f64 * 100.0 / total.max(1) as f64,
                total as f64 / 1_048_576.0
            )
        } else {
            format!("{:.1} MiB", done as f64 / 1_048_576.0)
        })
    }
}

/// The executable name the launcher starts (`.exe` on Windows only).
pub const GAME: &str = if cfg!(windows) {
    "openforce.exe"
} else {
    "openforce"
};

/// The game folder of the install location `location` ([`sf_install::game_home`]): what every part
/// of the setup works on, while the window shows the location itself. A package's location is its
/// game folder.
pub fn home(location: &Path) -> PathBuf {
    if sf_install::exe_dir().is_some_and(|dir| sf_install::is_package_dir(&dir)) {
        location.to_path_buf()
    } else {
        sf_install::game_home(location)
    }
}

/// The game that plays the install in `root`, for a setup with its exe in `here`: the install's
/// own copy, or the one the package carries beside the setup ([`sf_install::is_package_dir`]).
pub fn game_path(root: &Path, here: Option<&Path>) -> PathBuf {
    here.filter(|dir| sf_install::is_package_dir(dir))
        .map_or_else(|| sf_install::programs_dir(root), Path::to_path_buf)
        .join(GAME)
}

/// Whether `root` is an install the launcher can play: its game ([`game_path`]), and the
/// converted folder the setup writes (the manifest or the converted folders).
pub fn healthy(root: &Path) -> bool {
    game_path(root, sf_install::exe_dir().as_deref()).is_file()
        && (sf_install::holds_converted(root) || sf_install::is_install(root))
        && !crate::manifest::Manifest::load(root).stages.is_empty()
}

/// A size in words for the stage list (`1.2 GB`).
pub fn size_words(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS.first().unwrap_or(&"B"))
    } else {
        format!("{value:.1} {}", UNITS.get(unit).unwrap_or(&"GiB"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openforce-launcher-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sizes_read_in_the_units_a_player_knows() {
        assert_eq!(size_words(512), "512 B");
        assert_eq!(size_words(1536), "1.5 KiB");
        assert_eq!(size_words(3 * 1024 * 1024), "3.0 MiB");
        assert_eq!(size_words(2 * 1024 * 1024 * 1024), "2.0 GiB");
    }

    /// A healthy install is the game plus the converted record: a copied original without a
    /// setup run has no Play button. (Renamed from `the_play_screen_waits_for_a_ready_install`:
    /// the owner withdrew the Play screen on 11-29; the rule now gates the button.)
    #[test]
    fn the_play_button_waits_for_a_ready_install() {
        let root = scratch("healthy");
        assert!(!healthy(&root));
        std::fs::write(root.join(GAME), b"exe").unwrap();
        assert!(!healthy(&root), "no converted folder yet");
        std::fs::create_dir_all(root.join("textures")).unwrap();
        assert!(!healthy(&root), "no stage record yet");
        let mut manifest = crate::manifest::Manifest::default();
        manifest.stages.insert(
            "textures".to_string(),
            crate::manifest::StageRecord::default(),
        );
        manifest.save(&root).unwrap();
        assert!(healthy(&root));
        std::fs::remove_file(root.join(GAME)).unwrap();
        assert!(!healthy(&root));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The marker is the game's and the launcher's one channel: a launcher started next to it
    /// shows the pending release without asking the network.
    #[test]
    fn the_launcher_reads_the_marker_the_game_wrote() {
        let root = scratch("marker");
        let pending = sf_install::PendingUpdate {
            tag: "v0.2.0".to_string(),
            asset: "openforce-v0.2.0-windows-x86_64.zip".to_string(),
            url: "http://x/zip".to_string(),
            size: 1234,
            sha256: "ab".repeat(32),
            sums_url: "http://x/sums".to_string(),
            feed: "http://x/release".to_string(),
            checked_at: 1,
            ..sf_install::PendingUpdate::default()
        };
        sf_install::write_pending(&root, &pending).unwrap();
        let launcher = Launcher::new(&root, &root, false);
        assert_eq!(
            launcher.pending.as_ref().map(|p| p.tag.as_str()),
            Some("v0.2.0")
        );
        assert!(launcher.automatic, "on by default");
        assert!(!launcher.busy());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The marker may wait in another folder than the programmes (the older `<install>\gamedata`
    /// layout): the launcher reads it from `--updates` and replaces the programmes in the install
    /// (`SETUP-01-18-2`, `SETUP-01-18-4`).
    #[test]
    fn the_marker_can_wait_in_another_folder_than_the_install() {
        let install = scratch("split-install");
        let gamedata = install.join("gamedata");
        std::fs::create_dir_all(&gamedata).unwrap();
        let pending = sf_install::PendingUpdate {
            tag: "v0.2.0".to_string(),
            checked_at: 1,
            ..sf_install::PendingUpdate::default()
        };
        sf_install::write_pending(&gamedata, &pending).unwrap();
        let launcher = Launcher::new(&install, &gamedata, false);
        assert_eq!(
            launcher.pending.as_ref().map(|p| p.tag.as_str()),
            Some("v0.2.0"),
            "the marker is read from the game folder"
        );
        assert_eq!(launcher.updates, gamedata);
        // The setting is the install's own file, not the game-data folder's.
        update::set_automatic(&install, false).unwrap();
        assert!(!Launcher::new(&install, &gamedata, false).automatic);
        let _ = std::fs::remove_dir_all(&install);
    }

    /// An update noticed during a setup run waits for the run's end: the apply replaces the
    /// setup's programmes, so starting it mid-install would restart the setup in the middle of
    /// the run (the run is `Setup::running`).
    #[test]
    fn an_update_waits_while_a_setup_run_is_under_way() {
        let root = scratch("run-waits");
        let pending = sf_install::PendingUpdate {
            tag: "v0.2.0".to_string(),
            asset: "openforce-v0.2.0-windows-x86_64.zip".to_string(),
            url: "http://127.0.0.1:1/zip".to_string(),
            size: 10,
            sha256: "ab".repeat(32),
            sums_url: "http://127.0.0.1:1/sums".to_string(),
            checked_at: 1,
            ..sf_install::PendingUpdate::default()
        };
        sf_install::write_pending(&root, &pending).unwrap();
        let mut launcher = Launcher::new(&root, &root, false);
        assert!(launcher.automatic, "on by default");
        // A run is under way: the automatic apply does not start, and the marker stays.
        for _ in 0..3 {
            launcher.poll(&root, true);
        }
        assert!(!launcher.busy(), "no apply while a setup run is under way");
        assert!(launcher.auto_tried.is_none(), "not even tried");
        assert!(
            sf_install::read_pending(&root).is_some(),
            "the marker waits"
        );
        // The run ended: the same marker is applied now (it fails at the unreachable URL).
        launcher.poll(&root, false);
        assert!(launcher.busy(), "the apply starts once the run is over");
        let started = Instant::now();
        while launcher.busy() && started.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
            launcher.poll(&root, false);
        }
        assert!(!launcher.busy(), "the worker answered");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// With automatic installation on, the launcher starts the apply by itself (here it fails at
    /// the unreachable sums URL and keeps the marker); with the setting off it touches nothing.
    #[test]
    fn the_launcher_applies_by_itself_only_when_the_setting_is_on() {
        for (on, expect_busy) in [(true, true), (false, false)] {
            let root = scratch(&format!("auto-{on}"));
            if !on {
                update::set_automatic(&root, false).unwrap();
            }
            let pending = sf_install::PendingUpdate {
                tag: "v0.2.0".to_string(),
                asset: "openforce-v0.2.0-windows-x86_64.zip".to_string(),
                url: "http://127.0.0.1:1/zip".to_string(),
                size: 10,
                sha256: "ab".repeat(32),
                sums_url: "http://127.0.0.1:1/sums".to_string(),
                checked_at: 1,
                ..sf_install::PendingUpdate::default()
            };
            sf_install::write_pending(&root, &pending).unwrap();
            let mut launcher = Launcher::new(&root, &root, false);
            launcher.poll(&root, false);
            assert_eq!(launcher.busy(), expect_busy, "automatic {on}");
            if expect_busy {
                let started = Instant::now();
                while launcher.busy() && started.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(20));
                    launcher.poll(&root, false);
                }
                assert!(!launcher.busy(), "the worker answered");
                assert!(!launcher.error.is_empty(), "the failure is shown");
                assert!(
                    sf_install::read_pending(&root).is_some(),
                    "the marker survives a failed apply"
                );
            } else {
                assert!(sf_install::read_pending(&root).is_some(), "untouched");
            }
            let _ = std::fs::remove_dir_all(&root);
        }
    }
}

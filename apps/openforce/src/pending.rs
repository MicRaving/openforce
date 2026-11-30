// SPDX-License-Identifier: GPL-3.0-or-later
//! The updater's game-side half: the background check, the apply helper and the menu banner.
//!
//! Owner decision (2026-11-28): the updater must actively nudge. `openforce.exe` starts a short,
//! detached check (`openforce-setup.exe --check-pending`) at most once per 12 h; when the check
//! finds a newer release it writes `<game folder>/updates/pending.json`, and the main menu and
//! the free-game panel show one line: "OpenForce <tag> is available - it installs when you
//! quit" (or "... open Details to install it" when automatic installation is off), with Later and
//! Details. Nothing blocks, nothing is modal, no save is touched.
//!
//! A second detached helper (`--apply-pending --wait-pid <this pid>`) waits for this process and
//! every other program of the install, then applies the update. The game itself never downloads,
//! never writes a program and never elevates: the launcher's setting decides whether the helper
//! installs automatically (default on), and the helper leaves the marker alone when it is off.
//!
//! The marker's format is [`sf_install::PendingUpdate`]; the launcher reads the same file. A
//! scenario or a lane points the game at its own folder with `OPENFORCE_UPDATE_DIR` (see
//! `docs/TESTING.md`); a normal start uses the game-data folder and the exe's own folder.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The launcher/updater programme beside the game.
pub const SETUP: &str = "openforce-setup.exe";
/// A dev/harness override for the setup programme's path (a build tree's `target\debug`).
pub const SETUP_ENV: &str = "OPENFORCE_SETUP";
/// A dev/harness override for the folder the marker is read from (`OPENFORCE_UPDATE_DIR`).
pub const UPDATE_DIR_ENV: &str = "OPENFORCE_UPDATE_DIR";
/// How often the game looks for a marker the check wrote.
const POLL: Duration = Duration::from_secs(2);

/// The band the banner occupies, in window pixels, and its two buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BannerLayout {
    pub height: u32,
    /// The "Later" button's left edge and width.
    pub later: (i32, u32),
    /// The "Details" button's left edge and width.
    pub details: (i32, u32),
}

impl BannerLayout {
    /// The layout for a window: the buttons sit at the right, the text runs from the left and is
    /// clipped by the surface when the window is narrow.
    pub fn for_width(width: u32) -> BannerLayout {
        let width = width.max(1);
        let details_w = 74u32;
        let later_w = 58u32;
        let gap = 14i32;
        let details = (width as i32 - 16 - details_w as i32, details_w);
        let later = (details.0 - gap - later_w as i32, later_w);
        BannerLayout {
            height: 34,
            later,
            details,
        }
    }

    /// Which button a window point is on, if any.
    pub fn hit(&self, x: i32, y: i32) -> Option<BannerButton> {
        if !(0..self.height as i32).contains(&y) {
            return None;
        }
        let within = |(left, width): (i32, u32)| x >= left && x < left + width as i32;
        if within(self.details) {
            Some(BannerButton::Details)
        } else if within(self.later) {
            Some(BannerButton::Later)
        } else if x >= 0 {
            Some(BannerButton::None)
        } else {
            None
        }
    }
}

/// What a banner press asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerButton {
    /// A press on the strip's text: it does nothing (the banner is not a modal).
    None,
    Later,
    Details,
}

/// The game's pending-update state.
pub struct PendingUpdates {
    marker: Option<sf_install::PendingUpdate>,
    /// The marker was dismissed for this session (Later).
    dismissed: bool,
    /// The folder the marker is read from.
    root: Option<PathBuf>,
    /// The setup programme (`openforce-setup.exe`) this install runs.
    setup: Option<PathBuf>,
    /// The install root the helper and the launcher are told about (`--location`): where the
    /// programmes are, which is never the game-data folder.
    install: Option<PathBuf>,
    /// The owner's setting (default on): program updates install by themselves after a quit. The
    /// banner says so, or says to install from Details when it is off (`SETUP-01-18-3`).
    automatic: bool,
    last_poll: Option<Instant>,
    helper_spawned: bool,
    check_spawned: bool,
    /// The one-line note when the helper could not start (a log line, not a dialog).
    pub note: String,
}

impl PendingUpdates {
    /// No background work: a scenario, a test or a headless run (the state a fixture fills).
    pub fn idle() -> PendingUpdates {
        PendingUpdates {
            marker: None,
            dismissed: false,
            root: None,
            setup: None,
            install: None,
            automatic: true,
            last_poll: None,
            helper_spawned: false,
            check_spawned: false,
            note: String::new(),
        }
    }

    /// The real start: resolve the folder and the setup programme, look for a marker, and start
    /// the check (once per 12 h) or the apply helper (when a marker waits).
    pub fn start(install: Option<&Path>) -> PendingUpdates {
        let mut updates = PendingUpdates::idle();
        let exe = sf_install::exe_dir();
        // The OpenForce folder (where the programmes are) is the exe's own folder; the original
        // SpellForce installation the game reads from is a different thing and never the update's
        // target.
        updates.install = exe.clone().or_else(|| install.map(Path::to_path_buf));
        let gamedata = std::env::var_os(sf_install::GAMEDATA_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        // The marker lives in the game-data folder the setup converts into (the install root in
        // the current layout); the exe's folder is the fallback.
        let root = std::env::var_os(UPDATE_DIR_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or(gamedata)
            .or_else(|| exe.clone())
            .or_else(|| updates.install.clone());
        updates.root = root.clone();
        updates.setup = setup_program(root.as_deref(), exe.as_deref(), updates.install.as_deref());
        updates.automatic = updates
            .install
            .as_deref()
            .is_none_or(sf_install::automatic_updates);
        if let Some(root) = &root {
            updates.marker = sf_install::read_pending(root);
        }
        updates.begin(root.as_deref());
        updates
    }

    /// The check (when due) and the helper (when a marker waits). Called once at start and again
    /// when the marker appears later. The 12 h record is the install's (`SETUP-01-18-2`): the
    /// marker's folder does not gate it.
    fn begin(&mut self, root: Option<&Path>) {
        let Some(root) = root else {
            return;
        };
        let Some(install) = self.install.clone() else {
            return;
        };
        if self.marker.is_some() {
            self.spawn_helper(root);
        } else if !self.check_spawned && sf_install::check_due(&install, sf_install::unix_now()) {
            self.check_spawned = true;
            self.spawn_setup(&check_args(&install, Some(root)));
        }
    }

    /// Look for the marker again (at most every [`POLL`]) and start the helper when it appears.
    pub fn poll(&mut self) {
        if self.last_poll.is_some_and(|at| at.elapsed() < POLL) {
            return;
        }
        self.last_poll = Some(Instant::now());
        let Some(root) = self.root.clone() else {
            return;
        };
        self.marker = sf_install::read_pending(&root);
        if self.marker.is_some() {
            self.spawn_helper(&root);
        }
    }

    /// The banner's line, when one is shown. What the line promises is the setting: with automatic
    /// installation on the update installs after this session's quit; with it off the marker waits
    /// for the launcher's own Install (`SETUP-01-18-3`).
    pub fn banner(&self) -> Option<String> {
        let marker = self.marker.as_ref()?;
        if self.dismissed {
            return None;
        }
        Some(if self.automatic {
            format!(
                "OpenForce {} is available - it installs when you quit",
                marker.tag
            )
        } else {
            format!(
                "OpenForce {} is available - open Details to install it",
                marker.tag
            )
        })
    }

    /// The tag the banner names (a scenario reads it without parsing the sentence).
    pub fn tag(&self) -> Option<&str> {
        self.marker.as_ref().map(|m| m.tag.as_str())
    }

    /// Later: hide the banner for this session (the marker and the helper stay).
    pub fn dismiss(&mut self) {
        self.dismissed = true;
    }

    /// A scenario fixture's switch for the automatic-update setting (a real start reads the
    /// install's `openforce.cfg`): what the banner promises follows the setting.
    pub fn set_automatic(&mut self, on: bool) {
        self.automatic = on;
    }

    /// Details: open the launcher, which shows the release, its stages and the update setting.
    /// The release page opens there once the repository is public.
    ///
    /// The launcher is told the **install** folder (`--location`, where `openforce.exe` and the
    /// setup live) and, when it is another one, the folder the marker waits in (`--updates`).
    /// The game-data folder is never the install: on the older `<install>\gamedata` layout it
    /// would make Play look for `openforce.exe` among the converted data (`SETUP-01-18-3`).
    pub fn open_launcher(&mut self) -> Result<(), String> {
        let Some(install) = self.install.clone() else {
            return Err("the install folder is unknown".to_string());
        };
        self.spawn_setup(&launcher_args(&install, self.root.as_deref()));
        Ok(())
    }

    /// A scenario fixture: write a marker into a scratch folder under the system's temporary
    /// folder and read it back through the same path a real check uses. No network is touched.
    /// Each call takes its own folder (the tests run in parallel and each removes its own).
    pub fn fixture(&mut self, tag: &str, stage: Option<(String, u64)>) -> Result<(), String> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("openforce-pending-{}-{n}", std::process::id()));
        let pending = sf_install::PendingUpdate {
            format: sf_install::PENDING_FORMAT,
            tag: tag.to_string(),
            asset: format!("openforce-{tag}-windows-x86_64.zip"),
            url: "http://fixture/zip".to_string(),
            size: 9_400_000,
            sha256: "ab".repeat(32),
            sums_url: "http://fixture/sums".to_string(),
            feed: "http://fixture/release".to_string(),
            checked_at: sf_install::unix_now(),
            stages: stage
                .map(|(name, size)| {
                    vec![sf_install::StageAsset {
                        name,
                        size,
                        url: String::new(),
                    }]
                })
                .unwrap_or_default(),
            error: String::new(),
        };
        sf_install::write_pending(&root, &pending).map_err(|e| e.to_string())?;
        self.root = Some(root);
        self.marker = sf_install::read_pending(self.root.as_deref().unwrap_or(Path::new(".")));
        self.dismissed = false;
        self.last_poll = Some(Instant::now());
        Ok(())
    }

    /// The helper: `--apply-pending --wait-pid <this pid>`, with the install folder and (when it
    /// is another one) the game-data folder the marker waits in (once a session).
    fn spawn_helper(&mut self, root: &Path) {
        if self.helper_spawned {
            return;
        }
        self.helper_spawned = true;
        let install = self.install.clone().unwrap_or_else(|| root.to_path_buf());
        self.spawn_setup(&helper_args(&install, Some(root), std::process::id()));
    }

    /// Run the setup programme detached (no console, no wait). The game never blocks on it.
    fn spawn_setup(&mut self, args: &[String]) {
        let Some(setup) = self.setup.as_deref() else {
            self.note = format!(
                "{SETUP} was not found; the update check needs the launcher beside the game"
            );
            eprintln!("spellforce: {}", self.note);
            return;
        };
        let mut command = std::process::Command::new(setup);
        command.args(args);
        if let Some(dir) = self.install.as_deref() {
            command.current_dir(dir);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // DETACHED_PROCESS | CREATE_NO_WINDOW: the check and the helper outlive the game and
            // must never hold a console or a window of it.
            command.creation_flags(0x0000_0008 | 0x0800_0000);
        }
        match command.spawn() {
            Ok(_) => {}
            Err(e) => {
                self.note = format!("could not start {}: {e}", setup.display());
                eprintln!("spellforce: {}", self.note);
            }
        }
    }
}

/// The background check's arguments: `--check-pending --location <install>`, plus
/// `--updates <game folder>` when the marker waits in another folder.
pub fn check_args(install: &Path, updates: Option<&Path>) -> Vec<String> {
    let mut args = vec![
        "--check-pending".to_string(),
        "--location".to_string(),
        install.display().to_string(),
    ];
    if let Some(updates) = updates.filter(|dir| *dir != install) {
        args.push("--updates".to_string());
        args.push(updates.display().to_string());
    }
    args
}

/// The launcher's arguments (the banner's Details): `--location <install>` - where the programmes
/// are, what Play starts and what an update replaces - plus `--updates <game folder>` when the
/// marker waits in another folder.
pub fn launcher_args(install: &Path, updates: Option<&Path>) -> Vec<String> {
    let mut args = vec!["--location".to_string(), install.display().to_string()];
    if let Some(updates) = updates.filter(|dir| *dir != install) {
        args.push("--updates".to_string());
        args.push(updates.display().to_string());
    }
    args
}

/// The apply helper's arguments: `--apply-pending --wait-pid <game pid> --location <install>`,
/// plus `--updates <game-data folder>` when the marker waits in another folder.
pub fn helper_args(install: &Path, updates: Option<&Path>, pid: u32) -> Vec<String> {
    let mut args = vec![
        "--apply-pending".to_string(),
        "--wait-pid".to_string(),
        pid.to_string(),
        "--location".to_string(),
        install.display().to_string(),
    ];
    if let Some(updates) = updates.filter(|dir| *dir != install) {
        args.push("--updates".to_string());
        args.push(updates.display().to_string());
    }
    args
}

/// The setup programme: `OPENFORCE_SETUP`, the install root, then beside the game.
fn setup_program(
    root: Option<&Path>,
    exe: Option<&Path>,
    install: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(SETUP_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return Some(path);
    }
    for dir in [root, exe, install].into_iter().flatten() {
        let candidate = dir.join(SETUP);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_banner_line_names_the_tag_and_that_it_waits_for_the_quit() {
        let mut updates = PendingUpdates::idle();
        assert_eq!(updates.banner(), None);
        updates
            .fixture("v0.2.0", Some(("textures_hd".to_string(), 2048)))
            .unwrap();
        assert_eq!(
            updates.banner().as_deref(),
            Some("OpenForce v0.2.0 is available - it installs when you quit")
        );
        assert_eq!(updates.tag(), Some("v0.2.0"));
        updates.dismiss();
        assert_eq!(updates.banner(), None, "Later hides it for the session");
        assert_eq!(updates.tag(), Some("v0.2.0"), "the update itself stays");
        let root = updates.root.clone().unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    /// The sentence follows the launcher's setting (`SETUP-01-18-3`): with automatic installation
    /// off nothing installs on quit, and the banner says where the install is instead.
    #[test]
    fn the_banner_line_follows_the_automatic_update_setting() {
        let mut updates = PendingUpdates::idle();
        updates.fixture("v0.2.0", None).unwrap();
        assert!(updates.automatic, "on by default");
        assert_eq!(
            updates.banner().as_deref(),
            Some("OpenForce v0.2.0 is available - it installs when you quit")
        );
        updates.set_automatic(false);
        assert_eq!(
            updates.banner().as_deref(),
            Some("OpenForce v0.2.0 is available - open Details to install it"),
            "automatic installation is off: nothing installs on quit"
        );
        updates.set_automatic(true);
        assert_eq!(
            updates.banner().as_deref(),
            Some("OpenForce v0.2.0 is available - it installs when you quit"),
            "back on: the sentence promises the quit again"
        );
        let root = updates.root.clone().unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    /// The strip's buttons are at the right, the rest of the strip swallows the press so a click
    /// on the banner never reaches a menu button under it.
    #[test]
    fn the_banner_buttons_are_hit_only_where_they_are_drawn() {
        let layout = BannerLayout::for_width(1280);
        let (later_x, later_w) = layout.later;
        let (details_x, details_w) = layout.details;
        assert!(details_x + details_w as i32 <= 1264);
        assert!(later_x > 0 && later_x + later_w as i32 <= details_x);
        assert_eq!(layout.hit(later_x + 1, 8), Some(BannerButton::Later));
        assert_eq!(
            layout.hit(details_x + details_w as i32 - 1, 8),
            Some(BannerButton::Details)
        );
        assert_eq!(layout.hit(20, 8), Some(BannerButton::None));
        assert_eq!(layout.hit(20, layout.height as i32), None);
        let narrow = BannerLayout::for_width(300);
        assert!(narrow.later.0 < narrow.details.0);
    }

    /// The startup hook's command lines: the check and the helper name the install and this
    /// process, and both name the game folder when the marker waits in another one.
    #[test]
    fn the_startup_hook_names_the_check_and_the_helpers_wait() {
        let root = Path::new(r"D:\Games\OpenForce");
        assert_eq!(
            check_args(root, Some(root)).join(" "),
            r"--check-pending --location D:\Games\OpenForce"
        );
        assert_eq!(
            helper_args(root, Some(root), 4242).join(" "),
            r"--apply-pending --wait-pid 4242 --location D:\Games\OpenForce"
        );
        // The game-data folder of an install whose converted data lives elsewhere is named too;
        // the programmes are always installed into the exe's folder.
        assert_eq!(
            helper_args(root, Some(Path::new(r"E:\GameData")), 4242).join(" "),
            r"--apply-pending --wait-pid 4242 --location D:\Games\OpenForce --updates E:\GameData"
        );
        assert_eq!(
            check_args(root, Some(Path::new(r"E:\GameData"))).join(" "),
            r"--check-pending --location D:\Games\OpenForce --updates E:\GameData"
        );
        // Details opens the launcher on the install, never on the game-data folder
        // (SETUP-01-18-3): the launcher's Play starts `<location>\openforce.exe` and its own check
        // and setting live there too.
        assert_eq!(
            launcher_args(root, Some(root)).join(" "),
            r"--location D:\Games\OpenForce"
        );
        assert_eq!(
            launcher_args(
                Path::new(r"D:\Games\OpenForce"),
                Some(Path::new(r"E:\GameData"))
            )
            .join(" "),
            r"--location D:\Games\OpenForce --updates E:\GameData"
        );
    }

    /// A marker in the update folder is what the banner reads; the check is due when no record
    /// exists, and the setup programme is found beside the game.
    #[test]
    fn the_game_reads_the_same_marker_the_launcher_writes() {
        let root =
            std::env::temp_dir().join(format!("openforce-pending-read-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let pending = sf_install::PendingUpdate {
            tag: "v0.2.0".to_string(),
            checked_at: 7,
            ..sf_install::PendingUpdate::default()
        };
        sf_install::write_pending(&root, &pending).unwrap();
        assert!(sf_install::read_pending(&root).is_some());
        assert!(sf_install::check_due(&root, 7), "no record: due");
        sf_install::write_last_check(&root, 7, "v0.2.0").unwrap();
        assert!(!sf_install::check_due(&root, 8), "inside the 12 h");
        assert!(sf_install::find_pending(Some(&root), None).is_some());
        let _ = std::fs::remove_dir_all(root);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The updater: "Check for updates" asks GitHub for the latest release, compares it with the
//! installed version, downloads the platform zip, checks it, and replaces the programs.
//!
//! * The release is `https://api.github.com/repos/MicRaving/openforce/releases/latest` (the
//!   repository is the workspace's `repository` field); the asset is
//!   `openforce-<tag>-windows-x86_64.zip`; `SHA256SUMS` (attached by `release.yml`) holds its hash.
//! * The download is checked against the size the release lists **and** the `SHA256SUMS` line; a
//!   mismatch is refused and nothing is replaced.
//! * Only the programs ([`crate::copy::PROGRAM_STEMS`]) are replaced, and the zip's
//!   `mods-included/` folder (the mods that ship with the program, [`crate::included`]) is put
//!   beside them as a whole; the player's `mods/` folder is never written. A 0.1.9 updater
//!   takes only top-level programs and skips every folder member, so it ignores that folder
//!   (`the_019_updater_skips_the_included_folder_without_failing`). Saves, the settings file,
//!   mods and the converted game folders are never touched. A program that is running (the
//!   updater itself) is renamed to `<name>.old` first and the new file copied in its place -
//!   Windows allows the rename of a running exe, not its overwrite; the `.old` file goes at the
//!   next run.
//! * All network access is behind [`Http`], so tests run against a local fake and never touch the
//!   network.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The release the updater follows.
pub const LATEST_URL: &str = "https://api.github.com/repos/MicRaving/openforce/releases/latest";
/// The environment variable that points the check at another release feed (`--feed` wins).
pub const FEED_ENV: &str = "OPENFORCE_UPDATE_FEED";
/// The checksum asset's name.
pub const SUMS_NAME: &str = "SHA256SUMS";
/// The release asset that lists the setup stages a release changed (`SETUP-01-18-5`). It is the
/// one place the list lives: the GitHub release document has no `stages` field, so `release.yml`
/// writes this asset and the launcher reads it from the release's own asset list.
pub const STAGES_NAME: &str = "stages.json";
/// The settings key the launcher writes: install program updates automatically (default on).
pub use sf_install::AUTOMATIC_KEY;

/// The platform suffix of the zip asset.
#[cfg(target_os = "windows")]
pub const PLATFORM: &str = "windows-x86_64";
/// A Mac has no program zip: the release carries its programs in the `.dmg`, and the check
/// says that the release has none for this platform.
#[cfg(target_os = "macos")]
pub const PLATFORM: &str = "macos-universal";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub const PLATFORM: &str = "linux-x86_64";
/// The most a release listing may be (a bound on what the API can make us read).
const MAX_JSON_BYTES: u64 = 4 << 20;

/// The network, as the updater needs it.
pub trait Http {
    /// A small text document (the release listing, the checksums).
    fn get_text(&self, url: &str) -> Result<String, String>;
    /// Download `url` into `dest`, calling `progress(done, total)` (total 0: unknown). Returns the size.
    fn download(&self, url: &str, dest: &Path, progress: &dyn Fn(u64, u64)) -> Result<u64, String>;
}

/// The real network: blocking HTTPS through `ureq` (rustls).
pub struct UreqHttp;

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(60))
        .user_agent("openforce-setup")
        .build()
}

impl Http for UreqHttp {
    fn get_text(&self, url: &str) -> Result<String, String> {
        let response = agent()
            .get(url)
            .set("Accept", "application/vnd.github+json")
            .call()
            .map_err(|e| format!("{url}: {e}"))?;
        let mut text = String::new();
        response
            .into_reader()
            .take(MAX_JSON_BYTES)
            .read_to_string(&mut text)
            .map_err(|e| format!("{url}: {e}"))?;
        Ok(text)
    }

    fn download(&self, url: &str, dest: &Path, progress: &dyn Fn(u64, u64)) -> Result<u64, String> {
        let response = agent().get(url).call().map_err(|e| format!("{url}: {e}"))?;
        let total: u64 = response
            .header("Content-Length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut reader = response.into_reader();
        let mut file =
            std::fs::File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        loop {
            let n = reader.read(&mut buf).map_err(|e| format!("{url}: {e}"))?;
            if n == 0 {
                break;
            }
            file.write_all(buf.get(..n).unwrap_or(&[]))
                .map_err(|e| format!("{}: {e}", dest.display()))?;
            done += n as u64;
            progress(done, total);
        }
        Ok(done)
    }
}

/// One downloadable file of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// A release as the updater uses it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub assets: Vec<Asset>,
}

impl Release {
    /// Read the GitHub API's release document.
    pub fn parse(json: &str) -> Result<Release, String> {
        let value: serde_json::Value =
            serde_json::from_str(json).map_err(|e| format!("not a release listing: {e}"))?;
        let tag = value
            .get("tag_name")
            .and_then(serde_json::Value::as_str)
            .ok_or("the release has no tag_name")?
            .to_string();
        let assets = value
            .get("assets")
            .and_then(serde_json::Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|a| {
                        Some(Asset {
                            name: a.get("name")?.as_str()?.to_string(),
                            url: a.get("browser_download_url")?.as_str()?.to_string(),
                            size: a
                                .get("size")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(0),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Release { tag, assets })
    }

    /// The zip for this platform: `openforce-<tag>-<platform>.zip`.
    pub fn zip_asset(&self) -> Option<&Asset> {
        let wanted = format!("openforce-{}-{PLATFORM}.zip", self.tag);
        self.assets.iter().find(|a| a.name == wanted)
    }

    pub fn sums_asset(&self) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == SUMS_NAME)
    }

    /// The release's stage list (`stages.json`, see [`STAGES_NAME`]): what the setup page
    /// screen shows and downloads none of by itself. A release without the asset changed no
    /// stage; one whose list cannot be read is treated the same way, because the list is a
    /// courtesy and must not hold back a program update (`SETUP-01-18-5`).
    pub fn stages(&self, http: &dyn Http) -> Vec<sf_install::StageAsset> {
        let Some(asset) = self.assets.iter().find(|a| a.name == STAGES_NAME) else {
            return Vec::new();
        };
        http.get_text(&asset.url)
            .map_err(|e| e.to_string())
            .and_then(|text| stages_from_json(&text, &self.assets))
            .unwrap_or_default()
    }
}

/// The `stages.json` body: the setup stages a release marks as changed.
///
/// ```json
/// {"stages": [{"name": "textures_hd", "file": "openforce-v0.2.0-textures_hd.ofpak"},
///             {"name": "models"}]}
/// ```
///
/// `name` is required (an entry without one is skipped); `size` is the pack's size in bytes, and
/// `file` names another asset of the same release whose download URL becomes the stage's. A stage
/// with neither `file` nor `url` is one the setup re-runs from the player's own installation: the
/// setup page says "press Install to convert it". `size` and `file` are optional because a release
/// job writes them from the files it attaches, and a stage may be listed before any file exists.
pub fn stages_from_json(
    text: &str,
    assets: &[Asset],
) -> Result<Vec<sf_install::StageAsset>, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("not a stage list: {e}"))?;
    let list = value
        .get("stages")
        .and_then(serde_json::Value::as_array)
        .ok_or("the stage list has no stages array")?;
    Ok(list
        .iter()
        .filter_map(|s| {
            let name = s.get("name")?.as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            let size = s
                .get("size")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            let explicit = s.get("url").and_then(serde_json::Value::as_str);
            let file = s.get("file").and_then(serde_json::Value::as_str);
            let url = explicit
                .map(str::to_string)
                .or_else(|| {
                    let file = file?;
                    assets
                        .iter()
                        .find(|a| a.name == file)
                        .map(|a| a.url.clone())
                })
                .unwrap_or_default();
            Some(sf_install::StageAsset {
                name: name.to_string(),
                size,
                url,
            })
        })
        .collect())
}

/// A dotted version (`v0.1.3`, `0.1.3`) as numbers; `None` when it is not one.
pub fn version_parts(text: &str) -> Option<Vec<u64>> {
    let text = text.trim().trim_start_matches(['v', 'V']);
    let core = text.split(['-', '+']).next().unwrap_or(text);
    let parts: Option<Vec<u64>> = core.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty())
}

/// Whether `latest` is newer than `installed` (missing parts count as 0).
pub fn is_newer(latest: &str, installed: &str) -> bool {
    let (Some(mut a), Some(mut b)) = (version_parts(latest), version_parts(installed)) else {
        return false;
    };
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

/// What a check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    UpToDate { latest: String },
    Available(Release),
}

/// Ask for the latest release and compare it with `installed`.
pub fn check(http: &dyn Http, url: &str, installed: &str) -> Result<Check, String> {
    let release = Release::parse(&http.get_text(url)?)?;
    if is_newer(&release.tag, installed) {
        Ok(Check::Available(release))
    } else {
        Ok(Check::UpToDate {
            latest: release.tag,
        })
    }
}

/// The hash `SHA256SUMS` lists for `file` (`<hex>  <name>` lines, as `sha256sum` writes them).
pub fn sum_for(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, name) = line.split_once(char::is_whitespace)?;
        let name = name.trim().trim_start_matches('*');
        (name == file && hash.len() == 64).then(|| hash.to_ascii_lowercase())
    })
}

/// The SHA-256 of a file, lower-case hex.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(buf.get(..n).unwrap_or(&[]));
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Download the release zip into `work` and refuse it unless its size and its `SHA256SUMS` line match.
pub fn fetch(
    http: &dyn Http,
    release: &Release,
    work: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<PathBuf, String> {
    let zip = release.zip_asset().ok_or_else(|| {
        format!(
            "the release {} has no openforce-{}-{PLATFORM}.zip for this platform",
            release.tag, release.tag
        )
    })?;
    let sums = release.sums_asset().ok_or_else(|| {
        format!(
            "the release {} has no {SUMS_NAME}; refusing an unchecked download",
            release.tag
        )
    })?;
    let expected = sum_for(&http.get_text(&sums.url)?, &zip.name)
        .ok_or_else(|| format!("{SUMS_NAME} has no line for {}", zip.name))?;
    std::fs::create_dir_all(work).map_err(|e| format!("{}: {e}", work.display()))?;
    let dest = work.join(&zip.name);
    let size = http.download(&zip.url, &dest, progress)?;
    if zip.size != 0 && size != zip.size {
        let _ = std::fs::remove_file(&dest);
        return Err(format!(
            "{} is {size} bytes; the release lists {}",
            zip.name, zip.size
        ));
    }
    let actual = sha256_file(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    if actual != expected {
        let _ = std::fs::remove_file(&dest);
        return Err(format!("{} failed its checksum", zip.name));
    }
    Ok(dest)
}

/// The release feed this run uses: `feed` (`--feed`), else `OPENFORCE_UPDATE_FEED`, else the
/// repository's latest release. The development override never replaces the default: it only
/// wins when it is given.
pub fn feed(feed: Option<&str>) -> String {
    feed.map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .or_else(|| {
            std::env::var(FEED_ENV)
                .ok()
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty())
        })
        .unwrap_or_else(|| LATEST_URL.to_string())
}

/// What a check found. [`Check::Available`] and the pending marker are written together.
///
/// `updates` is the folder the marker and its `updates/` folder live in (the game-data folder,
/// or the install when they are the same), and `install` is where the programmes are - the folder
/// the 12 h record belongs to, so the game's start and the launcher's share it even when the
/// converted data is elsewhere (`SETUP-01-18-2`).
pub fn check_pending(
    http: &dyn Http,
    feed_url: &str,
    updates: &Path,
    install: &Path,
    installed: &str,
    now: u64,
) -> Result<Check, String> {
    // The attempt is recorded first: a failed check (offline, a 404) is not repeated at every
    // start either.
    let _ = sf_install::write_last_check(install, now, "");
    let release = Release::parse(&http.get_text(feed_url)?)?;
    if !is_newer(&release.tag, installed) {
        // A marker for a release this build already is (an interrupted apply, a hand-downgrade)
        // must not stay: the banner would offer an update that installs nothing.
        sf_install::remove_pending(updates);
        let _ = sf_install::write_last_check(install, now, &release.tag);
        return Ok(Check::UpToDate {
            latest: release.tag,
        });
    }
    let zip = release.zip_asset().ok_or_else(|| {
        format!(
            "the release {} has no openforce-{}-{PLATFORM}.zip for this platform",
            release.tag, release.tag
        )
    })?;
    let sums = release.sums_asset().ok_or_else(|| {
        format!(
            "the release {} has no {SUMS_NAME}; refusing an unchecked download",
            release.tag
        )
    })?;
    let expected = sum_for(&http.get_text(&sums.url)?, &zip.name)
        .ok_or_else(|| format!("{SUMS_NAME} has no line for {}", zip.name))?;
    let pending = sf_install::PendingUpdate {
        format: sf_install::PENDING_FORMAT,
        tag: release.tag.clone(),
        asset: zip.name.clone(),
        url: zip.url.clone(),
        size: zip.size,
        sha256: expected,
        sums_url: sums.url.clone(),
        feed: feed_url.to_string(),
        checked_at: now,
        stages: release.stages(http),
        error: String::new(),
    };
    sf_install::write_pending(updates, &pending)
        .map_err(|e| format!("{}: {e}", sf_install::pending_path(updates).display()))?;
    let _ = sf_install::write_last_check(install, now, &release.tag);
    Ok(Check::Available(release))
}

/// Whether program updates install by themselves after OpenForce quits. Default on (the owner's
/// choice of 2026-11-28): the launcher's checkbox writes [`AUTOMATIC_KEY`] into the install's
/// `openforce.cfg`, and the game's banner reads the same line.
pub fn automatic(install: &Path) -> bool {
    sf_install::automatic_updates(install)
}

/// Write the automatic-update choice into the game's settings file, keeping every other line.
pub fn set_automatic(root: &Path, on: bool) -> std::io::Result<()> {
    let config = root.join(sf_install::CONFIG_FILE);
    let existing = std::fs::read_to_string(&config).unwrap_or_default();
    let text = crate::manifest::set_settings_value(
        &existing,
        &[(AUTOMATIC_KEY, Path::new(if on { "1" } else { "0" }))],
    );
    if let Some(parent) = config.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&config, text)
}

/// What an apply did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Apply {
    /// No marker: nothing to install.
    Nothing,
    /// The player turned automatic installation off: the marker stays, for the launcher's button.
    AutomaticOff,
    /// Another updater holds the lock: nothing was read or written.
    Busy,
    /// The programs were replaced.
    Applied(Replaced),
}

/// One updater at a time: `<root>/updates/apply.lock`, holding the owner's PID. A lock whose
/// process is gone (a crash, a killed helper) is taken over; a live one refuses.
#[derive(Debug)]
pub struct ApplyLock {
    path: PathBuf,
    pid: u32,
}

impl ApplyLock {
    /// Take the apply lock, or answer `None` when another updater holds it.
    pub fn take(root: &Path) -> Result<Option<ApplyLock>, String> {
        let path = sf_install::updates_dir(root).join("apply.lock");
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let me = std::process::id();
        for attempt in 0..2 {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    use std::io::Write;
                    let _ = write!(file, "{me}");
                    return Ok(Some(ApplyLock { path, pid: me }));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt == 0 => {
                    let other = std::fs::read_to_string(&path)
                        .ok()
                        .and_then(|text| text.trim().parse::<u32>().ok());
                    if other.is_some_and(process_alive) {
                        return Ok(None);
                    }
                    // The holder is gone: remove its lock and try once more.
                    let _ = std::fs::remove_file(&path);
                }
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        Ok(None)
    }

    /// The lock's own file (a test reads it).
    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ApplyLock {
    fn drop(&mut self) {
        // Only the lock this process wrote goes; a lock another updater took over (after a
        // suspend, say) is never removed by the previous holder.
        let ours = std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
            == Some(self.pid);
        if ours {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Download, check and apply the pending marker. The marker goes on success and stays with its
/// `error` on failure; the programs already replaced are put back (the zip is staged before any
/// program is touched, and every replaced program keeps its `.old`).
///
/// This is the automatic path: a player who turned automatic installation off keeps the marker
/// for the launcher's own button ([`apply_now`]).
pub fn apply_pending(
    http: &dyn Http,
    root: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<Apply, String> {
    apply_pending_in(http, root, root, progress)
}

/// [`apply_pending`] with the marker in `updates` and the programs in `install` (an install whose
/// converted game folder is elsewhere; the normal install passes the same folder twice).
pub fn apply_pending_in(
    http: &dyn Http,
    install: &Path,
    updates: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<Apply, String> {
    apply_pending_if(http, install, updates, true, progress)
}

/// The launcher's explicit Install button: it applies whatever the player asked for, even with
/// automatic installation off (the click is the consent).
pub fn apply_now(
    http: &dyn Http,
    root: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<Apply, String> {
    apply_pending_if(http, root, root, false, progress)
}

/// [`apply_now`] with the marker in `updates` and the programmes in `install` (the install whose
/// converted data lives in the older `<install>\gamedata` layout, or in the per-user cache).
pub fn apply_now_in(
    http: &dyn Http,
    install: &Path,
    updates: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<Apply, String> {
    apply_pending_if(http, install, updates, false, progress)
}

fn apply_pending_if(
    http: &dyn Http,
    install: &Path,
    updates: &Path,
    respect_setting: bool,
    progress: &dyn Fn(u64, u64),
) -> Result<Apply, String> {
    let Some(mut pending) = sf_install::read_pending(updates) else {
        return Ok(Apply::Nothing);
    };
    if respect_setting && !automatic(install) {
        return Ok(Apply::AutomaticOff);
    }
    let Some(_lock) = ApplyLock::take(updates)? else {
        return Ok(Apply::Busy);
    };
    match verified_apply(http, install, updates, &pending, progress) {
        Ok(done) => {
            sf_install::remove_pending(updates);
            let _ = std::fs::remove_file(sf_install::updates_dir(updates).join(&pending.asset));
            Ok(Apply::Applied(done))
        }
        Err(e) => {
            // The programs are as they were (the transaction put them back); keep the marker so
            // the launcher shows the failure and offers a retry.
            pending.error = e.clone();
            let _ = sf_install::write_pending(updates, &pending);
            Err(e)
        }
    }
}

/// The verified part of [`apply_pending`]: read the release's `SHA256SUMS` again, download the
/// zip, check its size and both hashes, then replace the programs.
fn verified_apply(
    http: &dyn Http,
    install_root: &Path,
    updates: &Path,
    pending: &sf_install::PendingUpdate,
    progress: &dyn Fn(u64, u64),
) -> Result<Replaced, String> {
    if !install_root.is_dir() {
        return Err(format!("{} is not a folder", install_root.display()));
    }
    if pending.sums_url.trim().is_empty() || pending.asset.trim().is_empty() {
        return Err("the pending marker names no checksum asset".to_string());
    }
    let listed = sum_for(&http.get_text(&pending.sums_url)?, &pending.asset)
        .ok_or_else(|| format!("{SUMS_NAME} has no line for {}", pending.asset))?;
    if !pending.sha256.is_empty() && listed != pending.sha256 {
        return Err(format!(
            "{} changed since it was offered; refusing it",
            pending.asset
        ));
    }
    let work = sf_install::updates_dir(updates);
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let dest = work.join(&pending.asset);
    let size = http.download(&pending.url, &dest, progress)?;
    if pending.size != 0 && size != pending.size {
        let _ = std::fs::remove_file(&dest);
        return Err(format!(
            "{} is {size} bytes; the release lists {}",
            pending.asset, pending.size
        ));
    }
    let actual = sha256_file(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    if actual != listed {
        let _ = std::fs::remove_file(&dest);
        return Err(format!("{} failed its checksum", pending.asset));
    }
    install(&dest, install_root)
}

/// The stems of the programs that hold the install (the game, the editor) - the processes an
/// apply waits for. [`sf_install::program_file`] gives the platform's spelling.
pub const INSTALL_PROGRAMS: [&str; 3] = ["openforce", "openforce-editor", "editor"];

/// One running process of this install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub pid: u32,
    pub name: String,
    pub path: PathBuf,
}

/// Whether `path` is a program of the install `root` (the name matters too: another copy of the
/// game elsewhere is not this install's).
pub fn is_install_program(path: &Path, root: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if !INSTALL_PROGRAMS
        .iter()
        .any(|stem| sf_install::is_program_file(name, stem))
    {
        return false;
    }
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(path).parent() == Some(canon(root).as_path()) || canon(path).starts_with(canon(root))
}

/// The programs of this install that run now, this process and its own pid excluded.
pub fn running_from(root: &Path) -> Vec<Running> {
    processes()
        .into_iter()
        .filter(|p| p.pid != std::process::id() && is_install_program(&p.path, root))
        .collect()
}

/// Every process a check can read: (pid, name, image path).
#[cfg(windows)]
fn processes() -> Vec<Running> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let mut out = Vec::new();
    // SAFETY: the snapshot handle is closed below; the entry struct is zeroed and its `dwSize`
    // is set as the API requires; the image path buffer is ours and its length is passed in.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            let pid = entry.th32ProcessID;
            if pid != 0 {
                let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if !process.is_null() {
                    let mut buffer = [0u16; 1024];
                    let mut len = buffer.len() as u32;
                    if QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut len) != 0 {
                        let path =
                            String::from_utf16_lossy(buffer.get(..len as usize).unwrap_or(&[]));
                        let name_len = entry
                            .szExeFile
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(entry.szExeFile.len());
                        let name = String::from_utf16_lossy(
                            entry.szExeFile.get(..name_len).unwrap_or(&[]),
                        );
                        out.push(Running {
                            pid,
                            name,
                            path: PathBuf::from(path),
                        });
                    }
                    CloseHandle(process);
                }
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    out
}

#[cfg(not(windows))]
fn processes() -> Vec<Running> {
    Vec::new()
}

/// Whether a process with this id runs.
#[cfg(windows)]
pub fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };
    if pid == 0 {
        return false;
    }
    // SAFETY: a query handle to the named process, closed below; waiting zero milliseconds only
    // asks whether it is still running.
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return false;
        }
        let state = WaitForSingleObject(handle, 0);
        CloseHandle(handle);
        state == WAIT_TIMEOUT
    }
}

#[cfg(not(windows))]
pub fn process_alive(pid: u32) -> bool {
    pid != 0 && Path::new("/proc").join(pid.to_string()).exists()
}

/// The wait rule, with its clock handed in: the game's process ends first, then every program of
/// the install; `sleep` answers `false` when the deadline passed. `true` when the install is
/// quiet.
pub fn wait_until_quiet_with(
    wait_pid: Option<u32>,
    alive: &mut dyn FnMut(u32) -> bool,
    running: &mut dyn FnMut() -> Vec<Running>,
    sleep: &mut dyn FnMut(&str) -> bool,
) -> Result<(), String> {
    if let Some(pid) = wait_pid {
        while alive(pid) {
            if !sleep("the game") {
                return Err(format!("the game (pid {pid}) did not end in time"));
            }
        }
    }
    loop {
        let busy = running();
        if busy.is_empty() {
            return Ok(());
        }
        if !sleep("the install's programs") {
            return Err("the install's programs are still running".to_string());
        }
    }
}

/// [`wait_until_quiet_with`] against this machine: the game's pid, then this install's programs,
/// for at most `timeout`.
pub fn wait_until_quiet(
    wait_pid: Option<u32>,
    root: &Path,
    timeout: std::time::Duration,
) -> Result<(), String> {
    let deadline = std::time::Instant::now() + timeout;
    let wait = std::time::Duration::from_millis(500);
    wait_until_quiet_with(
        wait_pid,
        &mut process_alive,
        &mut || running_from(root),
        &mut |_what| {
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(wait);
            true
        },
    )
}

/// What an install did.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Replaced {
    pub programs: Vec<String>,
    /// The ids of the mods the zip carried under `mods-included/` and that now sit beside the
    /// programs (modship27). The player's own `mods/` folder is never written.
    pub included: Vec<String>,
}

/// The name of the folder the packages carry the included mods under.
const INCLUDED: &str = crate::included::INCLUDED_DIR;

/// The path under `mods-included/` a zip member names (`<id>/<file>`), or `None` when the member
/// is not one of them or its path would leave the folder (an absolute path, `..`, a drive).
fn included_member(name: &str) -> Option<String> {
    let name = name.replace('\\', "/");
    let rest = name.strip_prefix(INCLUDED)?.strip_prefix('/')?;
    let parts: Vec<&str> = rest.split('/').collect();
    let safe = parts.len() >= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && *p != "." && *p != ".." && !p.contains(':'));
    safe.then(|| rest.to_string())
}

/// Put the zip's included mods beside the programs: the whole folder is written next to its
/// target first and swapped in, so a failure leaves the old one. Returns the mod ids placed.
fn place_included(install: &Path, files: &[(String, Vec<u8>)]) -> Result<Vec<String>, String> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let staging = install.join(format!("{INCLUDED}.new"));
    let target = install.join(INCLUDED);
    let _ = std::fs::remove_dir_all(&staging);
    let mut ids: Vec<String> = Vec::new();
    for (rel, bytes) in files {
        let path = staging.join(rel);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some(id) = rel.split('/').next() {
            if !ids.iter().any(|i| i == id) {
                ids.push(id.to_string());
            }
        }
    }
    let _ = std::fs::remove_dir_all(&target);
    std::fs::rename(&staging, &target).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        format!("cannot place {}: {e}", target.display())
    })?;
    Ok(ids)
}

/// Replace the programs in `install` with those in the verified `zip`. Nothing outside the
/// programs is written.
///
/// The apply is a transaction: every new program is written beside its target (`<name>.new`)
/// first, so a zip that cannot be unpacked or a folder that refuses a write changes nothing;
/// then the targets are moved aside to `<name>.old` and the new files placed. A failure in that
/// second phase puts every program it already replaced back and leaves no `.new` file, so a
/// half-applied update can never be run. The setup (the running updater) is replaced last. An
/// archive does not carry Unix permission bits, so a placed program is made executable there.
pub fn install(zip: &Path, install: &Path) -> Result<Replaced, String> {
    let mut archive = sf_pack::zip::Zip::open(zip).map_err(|e| e.to_string())?;
    let members = archive.members.clone();
    let mut staged: Vec<(String, Vec<u8>)> = Vec::new();
    let mut included: Vec<(String, Vec<u8>)> = Vec::new();
    for member in members.iter().filter(|m| !m.is_dir()) {
        if let Some(rel) = included_member(&member.name) {
            included.push((rel, archive.read(member).map_err(|e| e.to_string())?));
            continue;
        }
        let name = member.name.rsplit('/').next().unwrap_or(&member.name);
        // Only this platform's own spelling: a Windows program in a zip is not this platform's
        // program and never takes its place.
        let Some(stem) = crate::copy::PROGRAM_STEMS
            .iter()
            .find(|stem| name == sf_install::program_file(stem))
        else {
            continue;
        };
        if member.name.contains('/') {
            continue;
        }
        let bytes = archive.read(member).map_err(|e| e.to_string())?;
        staged.push((sf_install::program_file(stem), bytes));
    }
    if staged.is_empty() {
        return Err("the zip holds none of the programs".to_string());
    }
    // The setup is what runs the apply: it keeps its image until every other program is in place.
    let setup = sf_install::program_file("openforce-setup");
    staged.sort_by(|a, b| (a.0 == setup, &a.0).cmp(&(b.0 == setup, &b.0)));

    // Phase 1: unpack beside the targets. Nothing is replaced yet.
    for (name, bytes) in &staged {
        let tmp = install.join(format!("{name}.new"));
        if let Err(e) = std::fs::write(&tmp, bytes) {
            clean_staged(&staged, install);
            return Err(format!("{}: {e}", tmp.display()));
        }
    }

    // Phase 2: move each target aside, then its new file in. On a failure, put back the ones
    // already replaced.
    let mut done: Vec<(String, bool)> = Vec::new();
    for (name, _) in &staged {
        let target = install.join(name);
        let tmp = install.join(format!("{name}.new"));
        let old = old_path(&target);
        let had_old = target.exists();
        if had_old {
            let _ = std::fs::remove_file(&old);
            if let Err(e) = std::fs::rename(&target, &old) {
                roll_back(&done, install);
                clean_staged(&staged, install);
                return Err(format!("cannot move {} aside: {e}", target.display()));
            }
        }
        if let Err(e) = std::fs::rename(&tmp, &target) {
            if had_old {
                let _ = std::fs::rename(&old, &target);
            }
            roll_back(&done, install);
            clean_staged(&staged, install);
            return Err(format!("cannot place {}: {e}", target.display()));
        }
        make_executable(&target);
        done.push((name.clone(), had_old));
    }
    // The included mods come last and never fail the update: the programs are already in place,
    // and a folder that cannot be written is only a mod copy the Mods page offers again later.
    let included = place_included(install, &included).unwrap_or_default();
    Ok(Replaced {
        programs: staged.into_iter().map(|(name, _)| name).collect(),
        included,
    })
}

/// The name a replaced program waits under until the next start (`openforce.exe.old` on Windows,
/// `openforce.old` elsewhere: the extension would otherwise replace the program's own).
fn old_path(target: &Path) -> PathBuf {
    if target
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        target.with_extension("exe.old")
    } else {
        target.with_extension("old")
    }
}

/// Give a placed program the executable bit: an archive carries no Unix permission bits.
fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            let mut permissions = meta.permissions();
            permissions.set_mode(permissions.mode() | 0o755);
            let _ = std::fs::set_permissions(path, permissions);
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Put back every program a failed apply already replaced (`done` is in apply order).
fn roll_back(done: &[(String, bool)], install: &Path) {
    for (name, had_old) in done.iter().rev() {
        let target = install.join(name);
        let old = old_path(&target);
        let _ = std::fs::remove_file(&target);
        if *had_old {
            let _ = std::fs::rename(&old, &target);
        }
    }
}

/// Remove the unpacked `.new` files an aborted apply left (the ones already placed are gone).
fn clean_staged(staged: &[(String, Vec<u8>)], install: &Path) {
    for (name, _) in staged {
        let _ = std::fs::remove_file(install.join(format!("{name}.new")));
    }
}

/// Delete the `.old` programs a previous update left (call at start-up).
pub fn clean_old(install: &Path) {
    for stem in crate::copy::PROGRAM_STEMS {
        let name = sf_install::program_file(stem);
        let _ = std::fs::remove_file(old_path(&install.join(name)));
        // An install made on Windows keeps its `.exe` names off Windows too.
        let _ = std::fs::remove_file(install.join(format!("{stem}.exe.old")));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A program's name in this platform's spelling (`.exe` on Windows only).
    fn program(stem: &str) -> String {
        sf_install::program_file(stem)
    }
    use std::collections::HashMap;

    /// A network that is a map in memory.
    struct Fake {
        texts: HashMap<String, String>,
        files: HashMap<String, Vec<u8>>,
    }

    impl Http for Fake {
        fn get_text(&self, url: &str) -> Result<String, String> {
            self.texts.get(url).cloned().ok_or(format!("404 {url}"))
        }
        fn download(
            &self,
            url: &str,
            dest: &Path,
            progress: &dyn Fn(u64, u64),
        ) -> Result<u64, String> {
            let bytes = self.files.get(url).ok_or(format!("404 {url}"))?;
            std::fs::write(dest, bytes).map_err(|e| e.to_string())?;
            progress(bytes.len() as u64, bytes.len() as u64);
            Ok(bytes.len() as u64)
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openforce-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A stored (uncompressed) zip with the given members.
    fn stored_zip(members: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in members {
            let offset = out.len() as u32;
            let crc = {
                let mut c = flate2::Crc::new();
                c.update(data);
                c.sum()
            };
            out.extend(0x0403_4b50u32.to_le_bytes());
            out.extend([20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            out.extend(crc.to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend([0, 0]);
            out.extend(name.as_bytes());
            out.extend(*data);
            central.extend(0x0201_4b50u32.to_le_bytes());
            central.extend([20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            central.extend(crc.to_le_bytes());
            central.extend((data.len() as u32).to_le_bytes());
            central.extend((data.len() as u32).to_le_bytes());
            central.extend((name.len() as u16).to_le_bytes());
            central.extend([0u8; 12]);
            central.extend(offset.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let start = out.len() as u32;
        let count = members.len() as u16;
        out.extend(&central);
        out.extend(0x0605_4b50u32.to_le_bytes());
        out.extend([0, 0, 0, 0]);
        out.extend(count.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend((central.len() as u32).to_le_bytes());
        out.extend(start.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    fn sha_hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn fake_release(zip: &[u8], sums_hash: &str, listed_size: u64) -> (Fake, String) {
        let zip_name = format!("openforce-v0.1.3-{PLATFORM}.zip");
        let stage_name = "openforce-v0.1.3-textures_hd.ofpak".to_string();
        let listing = format!(
            r#"{{"tag_name":"v0.1.3","assets":[
              {{"name":"{zip_name}","browser_download_url":"http://x/zip","size":{listed_size}}},
              {{"name":"SHA256SUMS","browser_download_url":"http://x/sums","size":10}},
              {{"name":"{STAGES_NAME}","browser_download_url":"http://x/stages","size":10}},
              {{"name":"{stage_name}","browser_download_url":"http://x/stage","size":4096}}]}}"#
        );
        let mut texts = HashMap::new();
        texts.insert(LATEST_URL.to_string(), listing);
        texts.insert(
            "http://x/sums".to_string(),
            format!("{sums_hash}  {zip_name}\n"),
        );
        texts.insert(
            "http://x/stages".to_string(),
            format!(
                r#"{{"stages":[{{"name":"textures_hd","size":4096,"file":"{stage_name}"}},
                    {{"name":"models"}}]}}"#
            ),
        );
        let mut files = HashMap::new();
        files.insert("http://x/zip".to_string(), zip.to_vec());
        (Fake { texts, files }, zip_name)
    }

    /// The stage list is a release asset (`stages.json`), because the GitHub release document
    /// has no `stages` field: a `file` is resolved against the release's own assets, a stage
    /// without one is listed for the setup to re-run, and a broken list is no list.
    #[test]
    fn the_stage_list_is_read_from_its_release_asset() {
        let assets = vec![
            Asset {
                name: "openforce-v0.2.0-textures_hd.ofpak".to_string(),
                url: "https://example/x/textures_hd.ofpak".to_string(),
                size: 2048,
            },
            Asset {
                name: "openforce-v0.2.0-windows-x86_64.zip".to_string(),
                url: "https://example/x/zip".to_string(),
                size: 10,
            },
        ];
        let text = r#"{"stages": [
            {"name": "textures_hd", "size": 2048, "file": "openforce-v0.2.0-textures_hd.ofpak"},
            {"name": "models", "url": "https://example/direct/models.ofpak"},
            {"name": "faces"},
            {"size": 12},
            {"name": "  "}
        ]}"#;
        let stages = stages_from_json(text, &assets).unwrap();
        assert_eq!(
            stages,
            vec![
                sf_install::StageAsset {
                    name: "textures_hd".to_string(),
                    size: 2048,
                    url: "https://example/x/textures_hd.ofpak".to_string(),
                },
                sf_install::StageAsset {
                    name: "models".to_string(),
                    size: 0,
                    url: "https://example/direct/models.ofpak".to_string(),
                },
                sf_install::StageAsset {
                    name: "faces".to_string(),
                    size: 0,
                    url: String::new(),
                },
            ],
            "the unnamed entries are skipped"
        );
        assert!(stages_from_json("{\"stages\": []}", &assets)
            .unwrap()
            .is_empty());
        assert!(stages_from_json("not json", &assets).is_err());
        assert!(stages_from_json("{\"other\": 1}", &assets).is_err());
        // A release without the asset changed no stage.
        let (net, _) = fake_release(
            &stored_zip(&[(program("openforce").as_str(), b"new")]),
            "ab",
            1,
        );
        let listing = r#"{"tag_name":"v0.2.0","assets":[]}"#;
        let release = Release::parse(listing).unwrap();
        assert!(release.stages(&net).is_empty());
        // With the asset: the two stages the file lists, the pack's URL from the release.
        let release = Release::parse(net.texts.get(LATEST_URL).expect("the listing")).unwrap();
        let stages = release.stages(&net);
        assert_eq!(stages.len(), 2);
        let pack = stages.first().expect("the pack stage");
        assert_eq!(pack.name, "textures_hd");
        assert_eq!(pack.size, 4096);
        assert_eq!(pack.url, "http://x/stage");
        let converted = stages.get(1).expect("the entry without a file");
        assert!(
            converted.url.is_empty(),
            "models is converted, not downloaded"
        );
        // A list that cannot be read is treated as none: it must not stop a program update.
        let mut broken = Fake {
            texts: net.texts.clone(),
            files: HashMap::new(),
        };
        broken
            .texts
            .insert("http://x/stages".to_string(), "not json".to_string());
        assert!(release.stages(&broken).is_empty());
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert!(is_newer("v0.1.3", "0.1.2"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(!is_newer("v0.1.2", "0.1.2"));
        assert!(!is_newer("v0.1", "0.1.0"));
        assert!(!is_newer("nightly", "0.1.2"));
    }

    #[test]
    fn a_newer_release_is_offered_and_an_equal_one_is_not() {
        let zip = stored_zip(&[(program("openforce").as_str(), b"new")]);
        let (net, _) = fake_release(&zip, &sha_hex(&zip), zip.len() as u64);
        assert!(
            matches!(check(&net, LATEST_URL, "0.1.2"), Ok(Check::Available(r)) if r.tag == "v0.1.3")
        );
        assert!(matches!(
            check(&net, LATEST_URL, "0.1.3"),
            Ok(Check::UpToDate { .. })
        ));
    }

    #[test]
    fn the_download_is_checked_and_the_programs_replaced_keeping_the_rest() {
        let root = scratch("ok");
        let zip = stored_zip(&[
            (program("openforce").as_str(), b"new game"),
            (program("openforce-setup").as_str(), b"new setup"),
            ("README.txt", b"readme"),
        ]);
        let (net, _) = fake_release(&zip, &sha_hex(&zip), zip.len() as u64);
        let Ok(Check::Available(release)) = check(&net, LATEST_URL, "0.1.2") else {
            panic!("no update");
        };
        let install_dir = root.join("install");
        std::fs::create_dir_all(install_dir.join("saves")).unwrap();
        std::fs::write(install_dir.join(program("openforce")), b"old game").unwrap();
        std::fs::write(install_dir.join(program("openforce-setup")), b"old setup").unwrap();
        std::fs::write(install_dir.join("saves/a.sav"), b"save").unwrap();
        std::fs::write(install_dir.join("openforce.cfg"), b"cfg").unwrap();
        let file = fetch(&net, &release, &root.join("work"), &|_, _| {}).unwrap();
        let done = install(&file, &install_dir).unwrap();
        assert_eq!(done.programs.len(), 2);
        assert_eq!(
            std::fs::read(install_dir.join(program("openforce"))).unwrap(),
            b"new game"
        );
        assert_eq!(
            std::fs::read(install_dir.join(program("openforce-setup"))).unwrap(),
            b"new setup"
        );
        // The old programs sit aside until the next start; saves and settings are untouched.
        assert!(install_dir
            .join(format!("{}.old", program("openforce")))
            .is_file());
        assert!(!install_dir.join("README.txt").exists());
        assert_eq!(
            std::fs::read(install_dir.join("saves/a.sav")).unwrap(),
            b"save"
        );
        assert_eq!(
            std::fs::read(install_dir.join("openforce.cfg")).unwrap(),
            b"cfg"
        );
        clean_old(&install_dir);
        assert!(!install_dir
            .join(format!("{}.old", program("openforce")))
            .exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The release zip as 0.2.1 lays it out: programs at the top, the included mods and the
    /// texture upscaler in folders.
    fn release_zip(extra: &[(&str, &[u8])]) -> Vec<u8> {
        let (game, setup) = (program("openforce"), program("openforce-setup"));
        let mut members: Vec<(&str, &[u8])> = vec![
            (game.as_str(), b"new game"),
            (setup.as_str(), b"new setup"),
            ("README.txt", b"readme"),
            ("tools/realesrgan/models/m.bin", b"model"),
            (
                "mods-included/restored-content/sfmod.json",
                b"{\"id\":\"restored-content\"}",
            ),
            ("mods-included/restored-content/script/p6/a.lua", b"lua"),
            (
                "mods-included/restored-wares/sfmod.json",
                b"{\"id\":\"restored-wares\"}",
            ),
        ];
        members.extend_from_slice(extra);
        stored_zip(&members)
    }

    #[test]
    fn an_update_puts_the_new_mods_included_beside_the_programs_and_never_into_mods() {
        let root = scratch("included");
        let zip_bytes = release_zip(&[
            // A member that would leave the folder is dropped, whatever its spelling.
            ("mods-included/../evil.txt", b"x"),
            ("mods-included/x/../../evil2.txt", b"x"),
            ("mods-included\\y\\..\\..\\evil3.txt", b"x"),
            ("mods-included/C:/evil4.txt", b"x"),
            ("/mods-included/abs/evil5.txt", b"x"),
        ]);
        let (net, _) = fake_release(&zip_bytes, &sha_hex(&zip_bytes), zip_bytes.len() as u64);
        let Ok(Check::Available(release)) = check(&net, LATEST_URL, "0.1.2") else {
            panic!("no update");
        };
        let install_dir = root.join("install");
        // The state of an install made from the 0.2.0 zip: a stale included folder, and the
        // player's own mods folder with its list.
        std::fs::create_dir_all(install_dir.join("mods-included/restored-content")).unwrap();
        std::fs::write(
            install_dir.join("mods-included/restored-content/old.lua"),
            b"old",
        )
        .unwrap();
        std::fs::create_dir_all(install_dir.join("mods/restored-content")).unwrap();
        std::fs::write(
            install_dir.join("mods/restored-content/sfmod.json"),
            b"mine",
        )
        .unwrap();
        std::fs::write(install_dir.join("mods.json"), b"{\"mods\":[]}").unwrap();
        std::fs::write(install_dir.join(program("openforce")), b"old game").unwrap();
        let file = fetch(&net, &release, &root.join("work"), &|_, _| {}).unwrap();
        let done = install(&file, &install_dir).unwrap();
        assert_eq!(done.programs.len(), 2);
        assert_eq!(done.included, ["restored-content", "restored-wares"]);
        let inc = install_dir.join("mods-included");
        assert_eq!(
            std::fs::read(inc.join("restored-content/script/p6/a.lua")).unwrap(),
            b"lua"
        );
        assert!(inc.join("restored-wares/sfmod.json").is_file());
        assert!(
            !inc.join("restored-content/old.lua").exists(),
            "the folder is replaced whole"
        );
        assert!(!install_dir.join("mods-included.new").exists());
        // The player's own folder and list are as they were.
        assert_eq!(
            std::fs::read(install_dir.join("mods/restored-content/sfmod.json")).unwrap(),
            b"mine"
        );
        assert_eq!(
            std::fs::read(install_dir.join("mods.json")).unwrap(),
            b"{\"mods\":[]}"
        );
        // Nothing escaped the folder, and the upscaler folder is not unpacked by the updater.
        for evil in [
            "evil.txt",
            "evil2.txt",
            "evil3.txt",
            "evil4.txt",
            "evil5.txt",
        ] {
            assert!(
                !install_dir.join(evil).exists() && !root.join(evil).exists(),
                "{evil}"
            );
        }
        assert!(!install_dir.join("tools").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The 0.1.9 updater's rule for a zip member, as `git show v0.1.9:apps/openforce-setup/src/
    /// update.rs` has it: only a top-level file named like one of its programs is taken; every
    /// other member (a folder's file included) is skipped without an error.
    // 0.1.9 ran on Windows alone, so only the Windows test reads this rule.
    #[cfg(windows)]
    fn v019_takes(member: &str) -> bool {
        const PROGRAMS_019: [&str; 7] = [
            "spellforce.exe",
            "openforce.exe",
            "openforce-setup.exe",
            "sfkit.exe",
            "openforce-editor.exe",
            "editor.exe",
            "ffmpeg.exe",
        ];
        let name = member.rsplit('/').next().unwrap_or(member);
        !(member.contains('/') || !PROGRAMS_019.contains(&name))
    }

    // 0.1.9 only ever ran on Windows, whose program names the zip uses.
    #[cfg(windows)]
    #[test]
    fn the_019_updater_skips_the_included_folder_without_failing() {
        let zip_bytes = release_zip(&[]);
        let path = std::env::temp_dir().join(format!("of-019-{}.zip", std::process::id()));
        std::fs::write(&path, &zip_bytes).unwrap();
        let archive = sf_pack::zip::Zip::open(&path).unwrap();
        let taken: Vec<&str> = archive
            .members
            .iter()
            .filter(|m| !m.is_dir())
            .map(|m| m.name.as_str())
            .filter(|n| v019_takes(n))
            .collect();
        // Its programs are still found (the update is not refused as "none of the programs"),
        // and no member of mods-included/ is among them.
        assert_eq!(taken, ["openforce.exe", "openforce-setup.exe"]);
        assert!(!taken.iter().any(|n| n.contains("mods-included")));
        assert!(!v019_takes("mods-included/restored-content/sfmod.json"));
        assert!(!v019_takes("mods-included/restored-wares/sfmod.json"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_wrong_checksum_or_size_is_refused_and_nothing_is_kept() {
        let root = scratch("bad");
        let zip = stored_zip(&[(program("openforce").as_str(), b"new")]);
        let (net, _) = fake_release(&zip, &"0".repeat(64), zip.len() as u64);
        let Ok(Check::Available(release)) = check(&net, LATEST_URL, "0.1.2") else {
            panic!("no update");
        };
        let err = fetch(&net, &release, &root.join("work"), &|_, _| {}).unwrap_err();
        assert!(err.contains("checksum"), "{err}");
        assert!(std::fs::read_dir(root.join("work"))
            .unwrap()
            .next()
            .is_none());
        let (net, _) = fake_release(&zip, &sha_hex(&zip), zip.len() as u64 + 1);
        let Ok(Check::Available(release)) = check(&net, LATEST_URL, "0.1.2") else {
            panic!("no update");
        };
        let err = fetch(&net, &release, &root.join("work"), &|_, _| {}).unwrap_err();
        assert!(err.contains("bytes"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_sums_file_is_read_the_way_sha256sum_writes_it() {
        let hash = "ab".repeat(32);
        let text = format!("{hash}  openforce-v1-windows-x86_64.zip\n{hash} *other\n");
        assert_eq!(
            sum_for(&text, "openforce-v1-windows-x86_64.zip"),
            Some(hash.clone())
        );
        assert_eq!(sum_for(&text, "other"), Some(hash));
        assert!(sum_for(&text, "missing").is_none());
    }

    /// One updater at a time: the lock names its owner's PID, a second take is refused while it
    /// runs, and a lock left by a process that is gone is taken over.
    #[test]
    fn the_apply_lock_admits_one_updater_and_takes_over_a_dead_one() {
        let root = scratch("lock");
        let first = ApplyLock::take(&root).unwrap().expect("the first updater");
        let first_path = first.path().to_path_buf();
        assert!(first_path.is_file());
        assert!(ApplyLock::take(&root).unwrap().is_none(), "one at a time");
        drop(first);
        assert!(!first_path.exists(), "the owner's lock goes with it");
        let again = ApplyLock::take(&root).unwrap().expect("free again");
        drop(again);
        // A PID no process has (Windows reuses ids, so use a value above the API's range): the
        // lock is stale and the next updater takes over.
        std::fs::write(
            sf_install::updates_dir(&root).join("apply.lock"),
            "4294967290",
        )
        .unwrap();
        let takeover = ApplyLock::take(&root)
            .unwrap()
            .expect("a stale lock is taken over");
        assert_eq!(
            std::fs::read_to_string(takeover.path()).unwrap(),
            std::process::id().to_string()
        );
        drop(takeover);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The marker both programs read: what a check wrote comes back whole, and the 12 h rule
    /// never asks twice inside its period (nor locks a player out after a clock that moved back).
    #[test]
    fn the_pending_marker_round_trips_and_goes_stale_after_twelve_hours() {
        let root = scratch("marker");
        assert!(sf_install::check_due(&root, 1_000), "no record: due");
        let pending = sf_install::PendingUpdate {
            format: sf_install::PENDING_FORMAT,
            tag: "v0.2.0".to_string(),
            asset: "openforce-v0.2.0-windows-x86_64.zip".to_string(),
            url: "http://x/zip".to_string(),
            size: 99,
            sha256: "cd".repeat(32),
            sums_url: "http://x/sums".to_string(),
            feed: "http://x/release".to_string(),
            checked_at: 1_000,
            stages: vec![sf_install::StageAsset {
                name: "textures_hd".to_string(),
                size: 4096,
                url: String::new(),
            }],
            ..sf_install::PendingUpdate::default()
        };
        sf_install::write_pending(&root, &pending).unwrap();
        assert_eq!(sf_install::read_pending(&root), Some(pending.clone()));
        sf_install::write_last_check(&root, 1_000, "v0.2.0").unwrap();
        assert!(!sf_install::check_due_in(
            &root,
            1_000 + 11 * 3600,
            12 * 3600
        ));
        assert!(sf_install::check_due_in(
            &root,
            1_000 + 12 * 3600,
            12 * 3600
        ));
        // A record in the future (a clock that moved back) is due, not a lockout.
        sf_install::write_last_check(&root, 100_000, "v0.2.0").unwrap();
        assert!(sf_install::check_due(&root, 50));
        sf_install::remove_pending(&root);
        assert_eq!(sf_install::read_pending(&root), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The development override is a pointer, not a replaced default: `--feed` wins, the env
    /// var is next, and the GitHub latest-release feed stays for the public phase.
    #[test]
    fn the_feed_override_only_wins_when_it_is_given() {
        assert_eq!(
            feed(Some("http://local/release.json")),
            "http://local/release.json"
        );
        assert_eq!(feed(None), LATEST_URL);
        std::env::set_var(FEED_ENV, "http://env/release.json");
        assert_eq!(feed(None), "http://env/release.json");
        assert_eq!(
            feed(Some("http://cli/release.json")),
            "http://cli/release.json"
        );
        std::env::remove_var(FEED_ENV);
        assert_eq!(feed(None), LATEST_URL);
        assert_eq!(feed(Some("   ")), LATEST_URL, "a blank value is no pointer");
    }

    /// A check writes the marker with the release's own numbers; a marker for the build that is
    /// installed (an interrupted apply) is removed by the next check.
    #[test]
    fn a_check_writes_the_marker_and_an_equal_release_removes_it() {
        let root = scratch("check");
        let zip = stored_zip(&[(program("openforce").as_str(), b"new")]);
        let (net, zip_name) = fake_release(&zip, &sha_hex(&zip), zip.len() as u64);
        let check = check_pending(&net, LATEST_URL, &root, &root, "0.1.2", 700).unwrap();
        assert!(matches!(check, Check::Available(r) if r.tag == "v0.1.3"));
        let pending = sf_install::read_pending(&root).expect("the marker");
        assert_eq!(pending.tag, "v0.1.3");
        assert_eq!(pending.asset, zip_name);
        assert_eq!(pending.size, zip.len() as u64);
        assert_eq!(pending.sha256, sha_hex(&zip));
        assert_eq!(pending.sums_url, "http://x/sums");
        assert_eq!(pending.checked_at, 700);
        assert_eq!(sf_install::read_last_check(&root).unwrap().tag, "v0.1.3");
        // The same feed against the installed version: up to date, and the marker goes.
        assert!(matches!(
            check_pending(&net, LATEST_URL, &root, &root, "0.1.3", 800),
            Ok(Check::UpToDate { .. })
        ));
        assert_eq!(sf_install::read_pending(&root), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The launcher's setting: automatic program updates are on unless the settings file says
    /// otherwise, and the choice survives a rewrite of that file's other lines.
    #[test]
    fn automatic_program_updates_default_to_on_and_can_be_turned_off() {
        let root = scratch("automatic");
        std::fs::write(
            root.join(sf_install::CONFIG_FILE),
            b"# mine\nGraphic.Hdr = 0\n",
        )
        .unwrap();
        assert!(automatic(&root));
        set_automatic(&root, false).unwrap();
        assert!(!automatic(&root));
        let text = std::fs::read_to_string(root.join(sf_install::CONFIG_FILE)).unwrap();
        assert!(text.contains("Graphic.Hdr = 0") && text.contains(AUTOMATIC_KEY));
        set_automatic(&root, true).unwrap();
        assert!(automatic(&root));
        assert_eq!(text.matches(AUTOMATIC_KEY).count(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An install whose game-data folder is elsewhere: the marker (and the zip) live in that
    /// folder, the programs are replaced in the install folder, and the marker goes there.
    #[test]
    fn the_apply_can_read_the_marker_from_another_folder() {
        let root = scratch("split");
        let install_dir = root.join("install");
        let updates_dir = root.join("gamedata");
        std::fs::create_dir_all(&install_dir).unwrap();
        std::fs::create_dir_all(&updates_dir).unwrap();
        std::fs::write(install_dir.join(program("openforce")), b"old game").unwrap();
        let zip = stored_zip(&[(program("openforce").as_str(), b"new game")]);
        let (net, _) = fake_release(&zip, &sha_hex(&zip), zip.len() as u64);
        check_pending(&net, LATEST_URL, &updates_dir, &install_dir, "0.1.2", 1_000).unwrap();
        let done = apply_pending_in(&net, &install_dir, &updates_dir, &|_, _| {}).unwrap();
        assert!(matches!(done, Apply::Applied(_)));
        assert_eq!(
            std::fs::read(install_dir.join(program("openforce"))).unwrap(),
            b"new game"
        );
        assert_eq!(sf_install::read_pending(&updates_dir), None);
        assert!(!updates_dir
            .join("openforce-v0.1.3-windows-x86_64.zip")
            .exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The helper's wait rule: the game's own PID ends first, then no program of this install
    /// runs; a deadline that passes is an error, never a busy wait.
    #[test]
    fn the_helper_waits_for_the_game_then_for_the_installs_programs() {
        let mut alive_calls = 0;
        let mut alive = |_pid: u32| {
            alive_calls += 1;
            alive_calls <= 2
        };
        let mut running_calls = 0;
        let mut running = || {
            running_calls += 1;
            if running_calls < 2 {
                vec![Running {
                    pid: 7,
                    name: "openforce.exe".to_string(),
                    path: PathBuf::from(r"C:\OpenForce\openforce.exe"),
                }]
            } else {
                Vec::new()
            }
        };
        let mut sleeps = 0;
        let mut sleep = |_what: &str| {
            sleeps += 1;
            true
        };
        wait_until_quiet_with(Some(42), &mut alive, &mut running, &mut sleep).unwrap();
        assert_eq!(
            alive_calls, 3,
            "two polls that saw the game, one that saw its end"
        );
        assert_eq!(running_calls, 2);
        assert_eq!(sleeps, 3, "two waits for the game, one for the install");

        let mut never = |_pid: u32| true;
        let mut no_running = || Vec::new();
        let mut expired = |_what: &str| false;
        assert!(
            wait_until_quiet_with(Some(42), &mut never, &mut no_running, &mut expired).is_err()
        );
        // A pid that is already gone is no wait at all.
        let mut gone = |_pid: u32| false;
        let mut no_sleep = |_what: &str| {
            panic!("nothing to wait for");
        };
        wait_until_quiet_with(Some(42), &mut gone, &mut no_running, &mut no_sleep).unwrap();
    }

    /// A program counts as this install's by its image path, not by its name alone: a second copy
    /// of OpenForce elsewhere keeps its update (`crate::update::running_from`'s rule).
    #[test]
    fn only_the_programs_inside_this_install_hold_it() {
        let root = PathBuf::from(r"D:\Games\OpenForce");
        assert!(is_install_program(&root.join("openforce.exe"), &root));
        assert!(is_install_program(
            &root.join("sub").join("OPENFORCE-EDITOR.EXE"),
            &root
        ));
        assert!(!is_install_program(
            &PathBuf::from(r"D:\Other\openforce.exe"),
            &root
        ));
        assert!(!is_install_program(&root.join("sfkit.exe"), &root));
        assert!(!is_install_program(&root.join("save.sav"), &root));
    }

    /// The apply, from the marker to the programs: the release's SHA256SUMS is read again, the
    /// zip is checked, the programs are replaced with the setup last, and the marker goes.
    #[test]
    fn the_apply_verifies_then_replaces_and_clears_the_marker() {
        let root = scratch("apply");
        let zip = stored_zip(&[
            (program("openforce").as_str(), b"new game"),
            (program("sfkit").as_str(), b"new kit"),
            (program("openforce-setup").as_str(), b"new setup"),
            ("README.txt", b"readme"),
        ]);
        let (net, _) = fake_release(&zip, &sha_hex(&zip), zip.len() as u64);
        check_pending(&net, LATEST_URL, &root, &root, "0.1.2", 1_000).unwrap();
        for (name, old) in [
            (program("openforce"), b"old game".as_slice()),
            (program("sfkit"), b"old kit".as_slice()),
            (program("openforce-setup"), b"old setup".as_slice()),
        ] {
            std::fs::write(root.join(name), old).unwrap();
        }
        let done = apply_pending(&net, &root, &|_, _| {}).unwrap();
        let Apply::Applied(replaced) = done else {
            panic!("nothing applied: {done:?}");
        };
        assert_eq!(replaced.programs.len(), 3);
        assert_eq!(
            replaced.programs.last(),
            Some(&program("openforce-setup")),
            "the running updater is replaced last"
        );
        assert_eq!(
            std::fs::read(root.join(program("openforce"))).unwrap(),
            b"new game"
        );
        assert_eq!(
            std::fs::read(root.join(program("sfkit"))).unwrap(),
            b"new kit"
        );
        assert_eq!(
            std::fs::read(root.join(program("openforce-setup"))).unwrap(),
            b"new setup"
        );
        assert!(
            !root.join("README.txt").exists(),
            "nothing outside the programs"
        );
        assert_eq!(sf_install::read_pending(&root), None);
        assert!(!sf_install::updates_dir(&root)
            .join("openforce-v0.1.3-windows-x86_64.zip")
            .exists());
        // The old programs stay aside for the next start's clean_old.
        assert!(root.join(format!("{}.old", program("openforce"))).is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A target the system refuses to replace rolls the whole apply back: no program is new,
    /// no `.new` file is left, and the marker keeps the error for the launcher.
    #[test]
    fn a_refused_target_rolls_back_every_program_and_keeps_the_marker() {
        let root = scratch("rollback");
        let zip = stored_zip(&[
            (program("openforce").as_str(), b"new game"),
            (program("sfkit").as_str(), b"new kit"),
            (program("openforce-setup").as_str(), b"new setup"),
        ]);
        let (net, _) = fake_release(&zip, &sha_hex(&zip), zip.len() as u64);
        check_pending(&net, LATEST_URL, &root, &root, "0.1.2", 1_000).unwrap();
        for (name, old) in [
            ("openforce.exe", b"old game".as_slice()),
            ("sfkit.exe", b"old kit".as_slice()),
            ("openforce-setup.exe", b"old setup".as_slice()),
        ] {
            std::fs::write(root.join(name), old).unwrap();
        }
        // FILE_SHARE_READ only: the move aside is refused, as a running program's is.
        #[cfg(windows)]
        let held = {
            use std::os::windows::fs::OpenOptionsExt;
            Some(
                std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0x1)
                    .open(root.join("sfkit.exe"))
                    .unwrap(),
            )
        };
        #[cfg(not(windows))]
        let held: Option<std::fs::File> = None;
        let result = apply_pending(&net, &root, &|_, _| {});
        if held.is_none() {
            // Off Windows the lock cannot be made with the standard library; the transaction's
            // own order is covered above.
            let _ = result;
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        let error = result.unwrap_err();
        assert!(!error.is_empty());
        #[cfg(windows)]
        drop(held);
        assert_eq!(
            std::fs::read(root.join("openforce.exe")).unwrap(),
            b"old game",
            "the first program was put back"
        );
        assert_eq!(std::fs::read(root.join("sfkit.exe")).unwrap(), b"old kit");
        assert_eq!(
            std::fs::read(root.join("openforce-setup.exe")).unwrap(),
            b"old setup"
        );
        let leftovers: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".new"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let pending = sf_install::read_pending(&root).expect("the marker stays");
        assert!(!pending.error.is_empty(), "{pending:?}");
        // The program that was never touched still sits at its old place, and a retry works.
        apply_pending(&net, &root, &|_, _| {}).unwrap();
        assert_eq!(std::fs::read(root.join("sfkit.exe")).unwrap(), b"new kit");
        assert_eq!(sf_install::read_pending(&root), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The startup hook's action, headless and over a real HTTP socket: the feed names a newer
    /// release and its SHA256SUMS, and the marker under the game folder is written from it.
    #[test]
    fn the_startup_check_writes_the_marker_from_a_local_feed() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let zip_name = format!("openforce-v0.2.0-{PLATFORM}.zip");
        let hash = "ab".repeat(32);
        let listing = format!(
            r#"{{"tag_name":"v0.2.0","assets":[
              {{"name":"{zip_name}","browser_download_url":"http://127.0.0.1:{port}/zip","size":12345}},
              {{"name":"SHA256SUMS","browser_download_url":"http://127.0.0.1:{port}/sums","size":100}},
              {{"name":"{STAGES_NAME}","browser_download_url":"http://127.0.0.1:{port}/stages","size":100}}]}}"#
        );
        let stages = r#"{"stages": [{"name": "textures_hd", "size": 2048}]}"#.to_string();
        let sums = format!("{hash}  {zip_name}\n");
        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                let text = String::from_utf8_lossy(&request);
                let body = if text.starts_with("GET /sums") {
                    sums.clone()
                } else if text.starts_with("GET /stages") {
                    stages.clone()
                } else {
                    listing.clone()
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        let root = scratch("local-feed");
        let feed_url = format!("http://127.0.0.1:{port}/release.json");
        let check = check_pending(&UreqHttp, &feed_url, &root, &root, "0.1.9", 4_000).unwrap();
        assert!(matches!(check, Check::Available(r) if r.tag == "v0.2.0"));
        server.join().unwrap();
        let pending = sf_install::read_pending(&root).expect("the marker");
        assert_eq!(pending.tag, "v0.2.0");
        assert_eq!(pending.sha256, hash);
        assert_eq!(pending.size, 12_345);
        assert_eq!(pending.feed, feed_url);
        assert_eq!(pending.checked_at, 4_000);
        assert_eq!(pending.stages.len(), 1, "the changed stages are listed");
        assert_eq!(pending.stages.first().map(|s| s.size), Some(2048));
        assert!(sf_install::read_last_check(&root).is_some());
        let _ = std::fs::remove_dir_all(&root);
    }
}

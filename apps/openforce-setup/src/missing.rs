// SPDX-License-Identifier: GPL-3.0-or-later
//! A lone setup completes itself: whatever the release zip carries and the install folder lacks
//! (the game and the editor) is fetched from the OpenForce release of **the
//! setup's own version** (owner 2026-12-02). The third-party tools are not in the zip: the setup
//! downloads each from its own repository when the player starts the conversion that needs it
//! ([`crate::tools`]).
//!
//! * The release is `.../releases/tags/v<version>`; when that tag has no zip for this platform
//!   the latest release is used and the setup says so.
//! * The download is the updater's own ([`update::fetch`]: the listed size and the `SHA256SUMS`
//!   line), and the placement is the updater's own transaction ([`update::install_missing`]):
//!   only what is absent is written; a present file and the running setup never are.
//! * "Present" counts the folder the setup runs from too: the install stage copies the programs
//!   the setup has beside itself (`here`).
//! * Only Windows has a program zip. The Flatpak and the Mac app carry their programs in their
//!   package: there a missing program is reported with the release page, and nothing tries a
//!   Windows zip ([`CAN_FETCH`]).
//! * Nothing here asks first, and a failure never stops the rest of the setup: the caller shows
//!   the message with a retry and the release page link.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::update::{self, Http, OnlyMissing, Release};

/// Whether this platform has a program zip to fetch from (Windows only).
pub const CAN_FETCH: bool = cfg!(target_os = "windows");
/// The public release list, for the link a failure shows.
pub const RELEASES_PAGE: &str = "https://github.com/MicRaving/openforce/releases";

/// The page of one version's release.
pub fn release_page(version: &str) -> String {
    format!("{RELEASES_PAGE}/tag/v{version}")
}

/// The feed the install run (the job) fetches from; unset in a test, a dry run and a capture, so
/// those never touch the network.
static JOB_FEED: OnceLock<String> = OnceLock::new();

/// Turn the install run's own fetch on (once, at start).
pub fn set_job_feed(feed: String) {
    let _ = JOB_FEED.set(feed);
}

/// The install run's feed, when its fetch is on.
pub fn job_feed() -> Option<&'static str> {
    JOB_FEED.get().map(String::as_str)
}

/// The programs this fetch is for, each with the stems that count as present (an install made
/// before the rename still has `spellforce`; a build tree has `editor`).
const WANTED: [(&str, &[&str]); 2] = [
    ("openforce", &["openforce", "spellforce"]),
    ("openforce-editor", &["openforce-editor", "editor"]),
];

fn present_in(dir: &Path, stems: &[&str]) -> bool {
    stems
        .iter()
        .any(|stem| dir.join(sf_install::program_file(stem)).is_file())
}

/// The wanted programs (`openforce`, `openforce-editor`) that neither `dir` nor `here` (the
/// setup's own folder, whose programs the install stage copies) holds.
pub fn programs_missing(dir: &Path, here: Option<&Path>) -> Vec<&'static str> {
    // A package carries its programs (on macOS each in its own bundle): nothing is missing.
    if here.is_some_and(sf_install::is_package_dir) {
        return Vec::new();
    }
    let dir = &sf_install::programs_dir(dir);
    WANTED
        .iter()
        .filter(|(_, spellings)| {
            !present_in(dir, spellings) && !here.is_some_and(|h| present_in(h, spellings))
        })
        .map(|(stem, _)| *stem)
        .collect()
}

/// What the install folder lacks of what the release zip carries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    pub programs: Vec<&'static str>,
}

impl Needs {
    pub fn is_empty(&self) -> bool {
        self.programs.is_empty()
    }

    /// The missing programs in words: "The game", "The game and the editor".
    pub fn words(&self) -> String {
        let mut names: Vec<&str> = self
            .programs
            .iter()
            .map(|stem| {
                if *stem == "openforce" {
                    "game"
                } else {
                    "editor"
                }
            })
            .collect();
        let last = names.pop();
        match (names.is_empty(), last) {
            (_, None) => String::new(),
            (true, Some(only)) => format!("The {only}"),
            (false, Some(last)) => format!("The {} and the {last}", names.join(", the ")),
        }
    }
}

/// What `dir` lacks. `here` is the folder the setup runs from: a part it holds counts as
/// present, because the setup uses it from there or copies it.
pub fn needs(dir: &Path, here: Option<&Path>) -> Needs {
    Needs {
        programs: programs_missing(dir, here),
    }
}

/// The release document of `version` for a feed. The public feed is the repository's `latest`
/// release, whose tag form is `releases/tags/v<version>`; a development feed (`--feed`) is one
/// release document and stands for its own tag.
pub fn own_url(feed: &str, version: &str) -> String {
    match feed.strip_suffix("/releases/latest") {
        Some(base) => format!("{base}/releases/tags/v{version}"),
        None => feed.to_string(),
    }
}

/// What a fetch placed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fetched {
    pub programs: Vec<String>,
    /// The release the files came from.
    pub tag: String,
}

impl Fetched {
    /// One line for the page and the log.
    pub fn line(&self) -> String {
        format!(
            "downloaded {} from the release {}",
            self.programs.join(", "),
            self.tag
        )
    }
}

/// Fetch what `dir` lacks. Nothing is requested when nothing is missing. `here` is the setup's
/// own folder (see [`needs`]). `say` receives the lines the page and the log show; `progress`
/// the download's `(done, total)`.
pub fn fetch_missing(
    http: &dyn Http,
    feed: &str,
    version: &str,
    dir: &Path,
    here: Option<&Path>,
    progress: &dyn Fn(u64, u64),
    say: &dyn Fn(&str),
) -> Result<Fetched, String> {
    let want = needs(dir, here);
    if want.is_empty() {
        return Ok(Fetched::default());
    }
    say(&format!(
        "{} missing here; downloading from the OpenForce release v{version} ...",
        want.words(),
    ));
    let own = http
        .get_text(&own_url(feed, version))
        .ok()
        .and_then(|text| Release::parse(&text).ok())
        .filter(|release| release.zip_asset().is_some());
    let release = match own {
        Some(release) => release,
        None => {
            let release = Release::parse(&http.get_text(feed)?)?;
            say(&format!(
                "the release v{version} has no program zip for this platform; using the latest \
                 release {} instead",
                release.tag
            ));
            release
        }
    };
    if update::version_parts(&release.tag) != update::version_parts(version) {
        say(&format!(
            "the files come from {} (this setup is {version})",
            release.tag
        ));
    }
    let programs = sf_install::programs_dir(dir);
    std::fs::create_dir_all(&programs).map_err(|e| format!("{}: {e}", programs.display()))?;
    let work = sf_install::updates_dir(dir);
    let zip = update::fetch(http, &release, &work, progress)?;
    let placed = update::install_missing(
        &zip,
        &programs,
        &OnlyMissing {
            stems: &want.programs,
        },
    );
    let _ = std::fs::remove_file(&zip);
    let placed = placed?;
    Ok(Fetched {
        programs: placed.programs,
        tag: release.tag,
    })
}

/// The folder the setup runs from.
pub fn here() -> Option<PathBuf> {
    sf_install::exe_dir()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::update::tests::{scratch, sha_hex, stored_zip, Fake};
    use crate::update::{LATEST_URL, PLATFORM};
    use std::cell::RefCell;
    use std::collections::HashMap;

    const VERSION: &str = "0.2.1";

    fn program(stem: &str) -> String {
        sf_install::program_file(stem)
    }

    fn tag_url() -> String {
        own_url(LATEST_URL, VERSION)
    }

    /// A release document with the zip, its sums line and the given size.
    fn listing(tag: &str, size: u64) -> String {
        format!(
            r#"{{"tag_name":"{tag}","assets":[
              {{"name":"openforce-{tag}-{PLATFORM}.zip","browser_download_url":"http://x/{tag}/zip","size":{size}}},
              {{"name":"SHA256SUMS","browser_download_url":"http://x/{tag}/sums","size":10}}]}}"#
        )
    }

    /// The fake network for a zip: the release under the tag URL (`own`) or only as the latest.
    fn network(tag: &str, zip: &[u8], hash: &str, own: bool) -> Fake {
        let mut texts = HashMap::new();
        let url = if own {
            tag_url()
        } else {
            LATEST_URL.to_string()
        };
        texts.insert(url, listing(tag, zip.len() as u64));
        texts.insert(
            format!("http://x/{tag}/sums"),
            format!("{hash}  openforce-{tag}-{PLATFORM}.zip\n"),
        );
        let mut files = HashMap::new();
        files.insert(format!("http://x/{tag}/zip"), zip.to_vec());
        Fake { texts, files }
    }

    /// What the release zip carries: the three programs (the mod is inside the setup, the
    /// third-party tools are downloaded from their own repositories).
    fn release_zip() -> Vec<u8> {
        stored_zip(&[
            (program("openforce").as_str(), b"GAME"),
            (program("openforce-editor").as_str(), b"EDITOR"),
            (program("openforce-setup").as_str(), b"SETUP"),
            // An older release's folder: never placed.
            ("mods-included/demo/mod.toml", b"x"),
            ("NOTICE.txt", b"n"),
        ])
    }

    fn run(net: &Fake, dir: &Path, here: Option<&Path>) -> (Result<Fetched, String>, Vec<String>) {
        let said = RefCell::new(Vec::new());
        let result = fetch_missing(net, LATEST_URL, VERSION, dir, here, &|_, _| {}, &|line| {
            said.borrow_mut().push(line.to_string())
        });
        (result, said.into_inner())
    }

    fn read(dir: &Path, stem: &str) -> Option<Vec<u8>> {
        std::fs::read(dir.join(program(stem))).ok()
    }

    #[test]
    fn a_lone_setup_gets_the_game_and_the_editor_but_not_itself() {
        let zip = release_zip();
        let net = network("v0.2.1", &zip, &sha_hex(&zip), true);
        let dir = scratch("miss-lone");
        // The folder holds only the setup (the running one is never replaced).
        std::fs::write(dir.join(program("openforce-setup")), b"RUNNING").unwrap();
        let (result, said) = run(&net, &dir, Some(&dir));
        let done = result.unwrap();
        assert_eq!(read(&dir, "openforce").unwrap(), b"GAME");
        assert_eq!(read(&dir, "openforce-editor").unwrap(), b"EDITOR");
        assert_eq!(read(&dir, "openforce-setup").unwrap(), b"RUNNING");
        assert!(
            !dir.join("mods-included").exists(),
            "the mod is inside the setup"
        );
        assert!(
            !dir.join("NOTICE.txt").exists(),
            "only the parts the setup uses"
        );
        assert!(
            said[0].starts_with("The game and the editor missing here"),
            "{said:?}"
        );
        assert!(said[0].contains("v0.2.1"));
        let line = done.line();
        assert!(line.contains("v0.2.1"), "{line}");
        // Nothing is left half-written, and everything now counts as present.
        assert!(needs(&dir, Some(&dir)).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_missing_game_alone_is_fetched_and_what_is_present_is_left() {
        let zip = release_zip();
        let net = network("v0.2.1", &zip, &sha_hex(&zip), true);
        let dir = scratch("miss-game");
        std::fs::write(dir.join(program("openforce-editor")), b"MINE").unwrap();
        let (result, said) = run(&net, &dir, None);
        let done = result.unwrap();
        assert_eq!(done.programs, vec![program("openforce")]);
        assert_eq!(read(&dir, "openforce").unwrap(), b"GAME");
        assert_eq!(
            read(&dir, "openforce-editor").unwrap(),
            b"MINE",
            "never replaced"
        );
        assert_eq!(
            said[0],
            format!("The game missing here; downloading from the OpenForce release v{VERSION} ...")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_missing_editor_alone_is_fetched() {
        let zip = release_zip();
        let net = network("v0.2.1", &zip, &sha_hex(&zip), true);
        let dir = scratch("miss-editor");
        std::fs::write(dir.join(program("openforce")), b"MINE").unwrap();
        let (result, _) = run(&net, &dir, None);
        assert_eq!(result.unwrap().programs, vec![program("openforce-editor")]);
        assert_eq!(read(&dir, "openforce").unwrap(), b"MINE");
        assert_eq!(read(&dir, "openforce-editor").unwrap(), b"EDITOR");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_sits_beside_the_setup_counts_as_present() {
        let zip = release_zip();
        let net = network("v0.2.1", &zip, &sha_hex(&zip), true);
        let here = scratch("miss-here");
        let dir = scratch("miss-there");
        std::fs::write(here.join(program("openforce")), b"G").unwrap();
        std::fs::write(here.join(program("openforce-editor")), b"E").unwrap();
        let (result, said) = run(&net, &dir, Some(&here));
        assert_eq!(result.unwrap(), Fetched::default());
        assert!(
            said.is_empty(),
            "nothing to fetch: the install stage copies it"
        );
        assert!(read(&dir, "openforce").is_none());
        let _ = std::fs::remove_dir_all(&here);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_missing_makes_no_request_at_all() {
        struct Never;
        impl Http for Never {
            fn get_text(&self, url: &str) -> Result<String, String> {
                panic!("a request was made: {url}")
            }
            fn download(&self, url: &str, _: &Path, _: &dyn Fn(u64, u64)) -> Result<u64, String> {
                panic!("a download was made: {url}")
            }
        }
        let dir = scratch("miss-none");
        std::fs::write(dir.join(program("openforce")), b"G").unwrap();
        // The pre-rename and build-tree spellings count as present.
        std::fs::write(dir.join(program("editor")), b"E").unwrap();
        assert!(needs(&dir, None).is_empty());
        let done =
            fetch_missing(&Never, LATEST_URL, VERSION, &dir, None, &|_, _| {}, &|_| {}).unwrap();
        assert_eq!(done, Fetched::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_checksum_mismatch_places_nothing() {
        let zip = release_zip();
        let net = network("v0.2.1", &zip, &"0".repeat(64), true);
        let dir = scratch("miss-sum");
        let (result, _) = run(&net, &dir, None);
        assert!(result.unwrap_err().contains("checksum"));
        assert!(read(&dir, "openforce").is_none() && read(&dir, "openforce-editor").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn offline_is_a_message_and_the_folder_is_untouched() {
        let net = Fake {
            texts: HashMap::new(),
            files: HashMap::new(),
        };
        let dir = scratch("miss-offline");
        let (result, said) = run(&net, &dir, None);
        assert!(result.unwrap_err().contains("404"), "the reason is kept");
        assert_eq!(said.len(), 1, "the 'downloading' line came first");
        assert_eq!(
            needs(&dir, None).programs.len(),
            2,
            "still missing, still usable"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_own_tag_falls_back_to_the_latest_release_and_says_so() {
        let zip = release_zip();
        let net = network("v0.2.2", &zip, &sha_hex(&zip), false);
        let dir = scratch("miss-fallback");
        let (result, said) = run(&net, &dir, None);
        let done = result.unwrap();
        assert_eq!(done.tag, "v0.2.2");
        assert!(
            said.iter()
                .any(|l| l.contains("v0.2.1 has no program zip") && l.contains("v0.2.2")),
            "{said:?}"
        );
        assert!(read(&dir, "openforce").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The launcher starts the fetch by itself, not during a setup run, once per folder; the
    /// Play button waits (the launcher is busy) and a failure stays usable with a retry.
    #[test]
    fn the_launcher_fetches_by_itself_after_the_run_and_retries_on_demand() {
        use crate::launcher::Launcher;
        use std::sync::Arc;
        let zip = release_zip();
        let dir = scratch("miss-launcher");
        let mut launcher = Launcher::new(&dir, &dir, false);
        launcher.set_here(None);
        // The launcher asks for the release of its own version (the package's), so the fake
        // serves that tag under that tag's URL, whatever this module's fixed `VERSION` is.
        let own_tag = format!("v{}", crate::manifest::SETUP_VERSION);
        let mut net = network(&own_tag, &zip, &sha_hex(&zip), true);
        net.texts.insert(
            own_url(LATEST_URL, crate::manifest::SETUP_VERSION),
            listing(&own_tag, zip.len() as u64),
        );
        launcher.set_http(Arc::new(net));
        launcher.poll(&dir, false);
        assert!(!launcher.busy(), "off until the window turns it on");
        launcher.enable_fetch(LATEST_URL.to_string());
        launcher.poll(&dir, true);
        assert!(!launcher.busy(), "not during a setup run");
        launcher.poll(&dir, false);
        let started = std::time::Instant::now();
        if CAN_FETCH {
            assert!(launcher.fetching() && launcher.busy(), "Play waits");
            while launcher.busy() && started.elapsed().as_secs() < 20 {
                std::thread::sleep(std::time::Duration::from_millis(20));
                launcher.poll(&dir, false);
            }
            assert!(launcher.fetch_error.is_empty(), "{}", launcher.fetch_error);
            assert!(read(&dir, "openforce").is_some());
            assert!(launcher.fetch_line.starts_with("downloaded"));
        } else {
            assert!(!launcher.busy());
            assert!(launcher.fetch_line.contains("missing here"));
            assert!(launcher.fetch_line.contains("releases/tag/v"));
            assert!(read(&dir, "openforce").is_none(), "no Windows zip is tried");
        }
        let _ = std::fs::remove_dir_all(&dir);

        // A failure: a message, no loop, and Retry asks again.
        let dir = scratch("miss-launcher-fail");
        let mut launcher = Launcher::new(&dir, &dir, false);
        launcher.set_here(None);
        launcher.set_http(Arc::new(Fake {
            texts: HashMap::new(),
            files: HashMap::new(),
        }));
        launcher.enable_fetch(LATEST_URL.to_string());
        launcher.poll(&dir, false);
        while launcher.busy() && started.elapsed().as_secs() < 20 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            launcher.poll(&dir, false);
        }
        if CAN_FETCH {
            assert!(launcher.fetch_error.contains("could not download"));
            launcher.poll(&dir, false);
            assert!(!launcher.busy(), "one attempt per folder");
            launcher.retry_fetch();
            launcher.poll(&dir, false);
            assert!(launcher.busy(), "Retry asks again");
            while launcher.busy() && started.elapsed().as_secs() < 20 {
                std::thread::sleep(std::time::Duration::from_millis(20));
                launcher.poll(&dir, false);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_tag_url_follows_the_public_feed_only() {
        assert_eq!(
            tag_url(),
            "https://api.github.com/repos/MicRaving/openforce/releases/tags/v0.2.1"
        );
        assert_eq!(
            own_url("http://127.0.0.1:1/release.json", "0.2.1"),
            "http://127.0.0.1:1/release.json"
        );
        assert_eq!(
            release_page("0.2.1"),
            "https://github.com/MicRaving/openforce/releases/tag/v0.2.1"
        );
    }
}

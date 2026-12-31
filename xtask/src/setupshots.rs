// SPDX-License-Identifier: GPL-3.0-or-later
//! The setup's window proof (`cargo xtask setup-shots`): what a player clicks in the real
//! setup window's mod browser, played by the setup's own `--script` steps and compared with
//! approved references.
//!
//! A shot is `apps/openforce-setup/shots/<name>.shot`, one step per line, `#` comments:
//!
//! * `set window W H`, `set timeout 180s`, `set fixture plain|badsig`;
//! * `capture NAME` - the setup writes `NN_NAME.png` into the run's folder;
//! * `wait N` - frames of the window (the workers need frames to finish);
//! * any other line is a setup script step: `repo:tab:browse`, `repo:search:TEXT`,
//!   `repo:filter:KEY=V`, `repo:open:ID`, `repo:install`, `repo:accept`, `repo:pause:BYTES`,
//!   `repo:release`, `repo:offline`, `repo:refresh`, `mods:...`, `set:KEY=VALUE`.
//!
//! Every run gets its own install folder under `target/setup-shots/<name>/install` with two
//! installed mods (one updatable, one with a previous version), a trust store and - for the
//! handover shots - the handover file the game would write. The repository is a fixture
//! built by this file with throwaway minisign keys (never a real one), served by the setup's
//! in-process `LocalServer` (the `repo-fixture` feature; the dev profile only).
//!
//! The captures are compared with the references in `apps/openforce-setup/shots/golden/<name>/`
//! by the same `golden` module the game's scenarios use, with the whole frame exact. A sidecar
//! `{"pending": "why"}` marks a capture nobody has approved yet: it is reported PENDING, never
//! compared, and `--approve` skips it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use minisign::{KeyPair, PublicKey, SecretKey, SecretKeyBox};
use sf_mod::repo_state::{RepoMod, RepoState, StateOrigin};
use sf_mod::{
    Handover, HandoverHost, HandoverMod, HandoverReturn, HandoverTarget, LoadEntry, LoadList,
    ModVersion, RepoRef,
};
use sf_modrepo::index::{CompatHint, IndexDoc, ModEntry, Release, SetupReq, PACKAGE_SCHEMA};
use sf_modrepo::root::RootDoc;
use sf_modrepo::text;

use crate::golden;
use crate::scenarios::{self, Profile};

/// What to play or check.
#[derive(Clone, Copy, Debug)]
pub struct Options<'a> {
    /// Comma-separated shot names; all when `None`.
    pub only: Option<&'a str>,
    /// Approve the last run's captures of these shots (`all` for every one).
    pub approve: Option<&'a str>,
    /// Do not play: compare (or approve) the last run.
    pub no_run: bool,
    /// Compare the captures with the references.
    pub compare: bool,
    /// The setup's build profile (dev: the shots' own captures).
    pub profile: Profile,
    /// Print the plan and play nothing.
    pub list: bool,
    /// Take the machine's GPU slots from a stuck run.
    pub force: bool,
}

/// One line of a shot.
#[derive(Clone, Debug, PartialEq)]
enum Line {
    /// A setup script step, passed through.
    Step(String),
    /// `capture NAME`.
    Capture(String),
    /// `wait N` frames.
    Wait(u64),
}

/// A shot file: its settings and its lines in order.
#[derive(Clone, Debug, PartialEq)]
struct Shot {
    name: String,
    window: (u32, u32),
    timeout: Duration,
    /// The fixture variant: plain, or badsig (a corrupted index signature).
    badsig: bool,
    /// The shot pretends a game of the install runs (OPENFORCE_GAME_RUNNING=1).
    game_running: bool,
}

/// Where the shot files and references live.
fn shots_dir(root: &Path) -> PathBuf {
    root.join("apps").join("openforce-setup").join("shots")
}

fn golden_dir(root: &Path) -> PathBuf {
    shots_dir(root).join("golden")
}

/// The run folders (`target/setup-shots/<name>`).
fn runs_dir(root: &Path) -> PathBuf {
    root.join("target").join("setup-shots")
}

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);
const TIMEOUT_MARGIN: Duration = Duration::from_secs(120);

/// Parse a shot file.
fn parse(name: &str, text: &str) -> Result<(Shot, Vec<Line>), String> {
    let mut shot = Shot {
        name: name.to_string(),
        window: (1100, 940),
        timeout: DEFAULT_TIMEOUT,
        badsig: false,
        game_running: false,
    };
    let mut lines = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        let line_no = index + 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("set ") {
            {
                let (key, value) = rest
                    .split_once(' ')
                    .map(|(k, v)| (k.trim(), v.trim()))
                    .ok_or_else(|| format!("{name}:{line_no}: set needs a key and a value"))?;
                match key {
                    "window" => {
                        let (w, h) = value
                            .split_once(|c: char| c == 'x' || c.is_whitespace())
                            .ok_or_else(|| {
                                format!("{name}:{line_no}: set window needs W H or WxH")
                            })?;
                        let number = |s: &str| {
                            s.trim().parse::<u32>().map_err(|_| {
                                format!("{name}:{line_no}: set window needs numbers, got '{s}'")
                            })
                        };
                        shot.window = (number(w)?, number(h)?);
                    }
                    "timeout" => {
                        let secs: f64 = value
                            .trim_end_matches('s')
                            .trim()
                            .parse()
                            .map_err(|_| format!("{name}:{line_no}: set timeout needs seconds"))?;
                        shot.timeout = Duration::from_secs_f64(secs.max(1.0));
                    }
                    "game" => match value {
                        "running" => shot.game_running = true,
                        "not-running" => shot.game_running = false,
                        other => {
                            return Err(format!(
                                "{name}:{line_no}: set game takes running or not-running, got '{other}'"
                            ))
                        }
                    },
                    "fixture" => match value {
                        "plain" => shot.badsig = false,
                        "badsig" => shot.badsig = true,
                        other => {
                            return Err(format!(
                                "{name}:{line_no}: set fixture takes plain or badsig, got '{other}'"
                            ))
                        }
                    },
                    other => {
                        return Err(format!(
                            "{name}:{line_no}: unknown setting '{other}' (window, timeout, fixture)"
                        ))
                    }
                }
            }
            continue;
        }
        {
            {
                // A bare step line is the setup's vocabulary; wait/capture are the runner's.
                match line.split_once(':') {
                    Some(("wait", n)) => {
                        let n: u64 = n
                            .trim()
                            .parse()
                            .map_err(|_| format!("{name}:{line_no}: wait needs frames"))?;
                        lines.push(Line::Wait(n));
                    }
                    Some(("capture", name)) => {
                        if name.trim().is_empty() {
                            return Err(format!("{name}:{line_no}: capture needs a name"));
                        }
                        lines.push(Line::Capture(name.trim().to_string()));
                    }
                    _ => lines.push(Line::Step(line.to_string())),
                }
            }
        }
    }
    Ok((shot, lines))
}

/// The frames a shot needs: one per step, a wait's frames, one at the end.
fn frame_count(lines: &[Line]) -> u64 {
    let mut total = 1;
    for line in lines {
        total += match line {
            // The frame that reads a wait step sets it; the next n frames count it down.
            Line::Wait(n) => *n + 1,
            // A holding step has its frame plus the room its wait may take.
            Line::Step(step) if step.starts_with("repo:wait:") => 5001,
            _ => 1,
        };
    }
    total + 1
}

/// The setup's `--script` text.
fn script_of(lines: &[Line]) -> String {
    lines
        .iter()
        .map(|line| match line {
            Line::Step(step) => step.clone(),
            Line::Wait(n) => format!("wait:{n}"),
            Line::Capture(name) => format!("capture:{name}"),
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Throwaway minisign keys and the fixture repository they sign (never a real key).
struct Keys {
    root: KeyPair,
    index: KeyPair,
    author: KeyPair,
}

/// The fixture's fixed test keys: the captures show key ids and the root fingerprint, so a
/// new key per run would make every reference differ. Generated once for the tests, never used
/// by anything shipped.
const ROOT_PK: &str = "RWRpwYDQoWeyg+WMpe8iBKiPDN3cNDTfbbsedOXZu77cylMfTTZOJTa9";
const ROOT_SK: &str = "untrusted comment: rsign encrypted secret key\nRWQAAEIyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAacGA0KFnsoPVFDxBy1QLtT2vOwQ2o4KFDCUOZTnooyLROQu0/4BU6OWMpe8iBKiPDN3cNDTfbbsedOXZu77cylMfTTZOJTa9VtxgMZQStTqiJ/L5M1C8GnLur3vYb0cprZorft0h1To=\n";
const INDEX_PK: &str = "RWRqqyq4eTmu/xGBXgwUm1NdsKy0AS4ubO18xWDB/ahzhdoQVUjwVm1D";
const INDEX_SK: &str = "untrusted comment: rsign encrypted secret key\nRWQAAEIyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAaqsquHk5rv+7h9X6C9MAm07C6jnt23LSXex9NCkdOwFkkPP7z/KuVRGBXgwUm1NdsKy0AS4ubO18xWDB/ahzhdoQVUjwVm1DvaMqsFlYiZjnYFE2cfWj53NEcktR3OYQdvO2cOHufxw=\n";
const AUTHOR_PK: &str = "RWSDHyLpEc3dyBeqf4UGDrm/4RTaSnp8JG20GfVPY05Od1twqQlP1WwG";
const AUTHOR_SK: &str = "untrusted comment: rsign encrypted secret key\nRWQAAEIyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAgx8i6RHN3cgwmRPUy/DmSnITwXvyf5K1ZuVeQynJQ6CrLrWoXd9K6xeqf4UGDrm/4RTaSnp8JG20GfVPY05Od1twqQlP1WwGkIdKQgCCaCHSV+doOW1TU1jnRV4+QTEBaY4n77Qsh7w=\n";

fn fixed_key(pk: &str, sk: &str) -> KeyPair {
    KeyPair {
        pk: PublicKey::from_base64(pk).expect("a fixed test public key"),
        sk: SecretKey::from_unencrypted_box(
            SecretKeyBox::from_string(sk).expect("a fixed test secret key box"),
        )
        .expect("a fixed test secret key"),
    }
}

impl Keys {
    fn generate() -> Keys {
        Keys {
            root: fixed_key(ROOT_PK, ROOT_SK),
            index: fixed_key(INDEX_PK, INDEX_SK),
            author: fixed_key(AUTHOR_PK, AUTHOR_SK),
        }
    }

    fn keyid(pair: &KeyPair) -> String {
        let base = pair.pk.to_base64();
        sf_modrepo::minisig::keyid(&base).expect("a generated key has an id")
    }

    fn sign(pair: &KeyPair, data: &[u8]) -> String {
        minisign::sign(
            None,
            &pair.sk,
            data,
            Some("trusted comment: openforce setup shot"),
            Some("untrusted comment: fixture key"),
        )
        .expect("sign")
        .into_string()
    }
}

/// One mod of the fixture: its entry and its package files.
struct FixtureMod {
    id: &'static str,
    name: &'static str,
    summary: &'static str,
    kind: sf_mod::ModKind,
    tags: &'static [&'static str],
    versions: &'static [&'static str],
}

const FIXTURE_MODS: [FixtureMod; 3] = [
    FixtureMod {
        id: "greyfell_extended",
        name: "Greyfell Extended",
        summary: "More of Greyfell: two new maps and a longer campaign.",
        kind: sf_mod::ModKind::Campaign,
        tags: &["campaign"],
        versions: &["1.0.0", "1.1.0"],
    },
    FixtureMod {
        id: "emberdeep_maps",
        name: "Emberdeep Maps",
        summary: "Free-game maps of Emberdeep.",
        kind: sf_mod::ModKind::Mod,
        tags: &["maps"],
        versions: &["0.5.0"],
    },
    FixtureMod {
        id: "clean_ui",
        name: "Clean UI",
        summary: "A quieter interface: smaller bars, no glow.",
        kind: sf_mod::ModKind::Overlay,
        tags: &["ui"],
        versions: &["0.9.0"],
    },
];

/// What the fixture build produced.
struct Fixture {
    dir: PathBuf,
    /// The repository's id.
    repo: String,
    /// The root fingerprint.
    fingerprint: String,
    /// Every release by id and version: its sha256 and mod_hash.
    rows: Vec<(String, String, String, String)>,
}

/// Build the fixture repository folder (signed by throwaway keys) under `dir`.
fn build_fixture(dir: &Path) -> Result<Fixture, String> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    let keys = Keys::generate();
    let root_keyid = Keys::keyid(&keys.root);
    let index_keyid = Keys::keyid(&keys.index);
    let author_keyid = Keys::keyid(&keys.author);
    let root_text = serde_json::to_string_pretty(&serde_json::json!({
        "format": sf_modrepo::root::ROOT_FORMAT,
        "repo": "fixture",
        "name": "Fixture mods",
        "game": "sf1",
        "version": 1,
        "expires": "2040-01-01",
        "keys": {
            root_keyid.clone(): keys.root.pk.to_base64(),
            index_keyid.clone(): keys.index.pk.to_base64(),
        },
        "roles": {
            "root": { "keys": [root_keyid], "threshold": 1 },
            "index": { "keys": [index_keyid], "threshold": 1 },
        },
        "mirrors": [],
    }))
    .map_err(|e| e.to_string())?;
    let root = RootDoc::parse(root_text.as_bytes())?;
    write(dir, "root.json", root_text.as_bytes())?;
    write(
        dir,
        "root.json.minisig",
        Keys::sign(&keys.root, root_text.as_bytes()).as_bytes(),
    )?;

    let mut entries: Vec<ModEntry> = Vec::new();
    let mut rows: Vec<(String, String, String, String)> = Vec::new();
    for fixture in &FIXTURE_MODS {
        let mut releases = Vec::new();
        for version in fixture.versions {
            let mut files = vec![
                (
                    "sfmod.json".to_string(),
                    format!(
                        r#"{{"id":"{}","name":"{}","version":"{version}","kind":"{}"}}"#,
                        fixture.id,
                        fixture.name,
                        fixture.kind.as_str()
                    )
                    .into_bytes(),
                ),
                (
                    format!("sfsf/campaigns/{}.json", fixture.id),
                    format!(r#"{{"name":"{} {version}"}}"#, fixture.name).into_bytes(),
                ),
            ];
            // A map mod carries a map's bulk (the progress shot's paused download), and an
            // overlay carries a ui/ path (a restart change, never hot).
            match fixture.id {
                "emberdeep_maps" => {
                    // Incompressible bytes (an LCG's high bits): the package stays big
                    // enough for the paused progress capture.
                    let mut x = 0x1234_5678_9abc_def0u64;
                    let bytes: Vec<u8> = (0..1_500_000)
                        .map(|_| {
                            x = x
                                .wrapping_mul(6364136223846793005)
                                .wrapping_add(1442695040888963407);
                            (x >> 33) as u8
                        })
                        .collect();
                    files.push(("map/emberdeep/terrain.bin".to_string(), bytes));
                }
                "clean_ui" => files.push(("ui/layout/main.json".to_string(), b"{}".to_vec())),
                _ => {}
            }
            let package = sf_mod::package::build(fixture.id, version, None, files.clone())?;
            let sha256 = text::sha256_hex(&package);
            let mod_hash = sf_mod::package::stream_hash(&files);
            let file_name = format!("{}-{version}.ofpak", fixture.id);
            write(dir, &file_name, &package)?;
            let mut release = Release {
                version: ModVersion::parse(version).unwrap_or_default(),
                size: package.len() as u64,
                sha256: sha256.clone(),
                mod_hash: mod_hash.clone(),
                parts: Vec::new(),
                // The setup rewrites the authority to its fixture server's; the file name is
                // what matters.
                urls: vec![format!("http://127.0.0.1:1/{file_name}")],
                signature: String::new(),
                requires_openforce: SetupReq::Any,
                requires_package: PACKAGE_SCHEMA.to_string(),
                depends: Vec::new(),
                conflicts: Vec::new(),
                load_after: Vec::new(),
                published: text::Date::parse("2026-12-01").expect("a fixed date parses"),
                yanked: None,
                changelog: Some("The first release.".to_string()),
                compat: Some(CompatHint {
                    verdict: "Compatible".to_string(),
                    checked_with: "openforce fixture".to_string(),
                }),
                hot: fixture.kind == sf_mod::ModKind::Campaign,
            };
            release.signature = Keys::sign(&keys.author, &release.statement(fixture.id));
            rows.push((
                fixture.id.to_string(),
                version.to_string(),
                sha256,
                mod_hash,
            ));
            releases.push(release);
        }
        entries.push(ModEntry {
            id: fixture.id.to_string(),
            name: fixture.name.to_string(),
            summary: fixture.summary.to_string(),
            description: format!("{} (plain text.)", fixture.summary),
            authors: vec!["Fixture Author".to_string()],
            licence: "CC0-1.0".to_string(),
            redistributable: true,
            kind: fixture.kind,
            tags: fixture.tags.iter().map(|t| t.to_string()).collect(),
            homepage: Some("https://example.invalid/mod".to_string()),
            author_keys: vec![author_keyid.clone()],
            releases,
        });
    }
    let index = IndexDoc {
        repo: "fixture".to_string(),
        game: "sf1".to_string(),
        serial: 7,
        generated: text::Date::parse("2026-12-19").expect("a fixed date parses"),
        expires: text::Date::parse("2030-01-01").expect("a fixed date parses"),
        mods: entries,
        key_transfers: Vec::new(),
        revoked_keys: Vec::new(),
    };
    let index_text = index.to_json();
    write(dir, "index.json", index_text.as_bytes())?;
    write(
        dir,
        "index.json.minisig",
        Keys::sign(&keys.index, index_text.as_bytes()).as_bytes(),
    )?;
    Ok(Fixture {
        dir: dir.to_path_buf(),
        repo: "fixture".to_string(),
        fingerprint: root.fingerprint(),
        rows,
    })
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(dir.join(name), bytes).map_err(|e| format!("{name}: {e}"))
}

/// A copy of the fixture with a corrupted index signature (the bad-signature shot).
fn corrupt_fixture(from: &Path, to: &Path) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(to);
    copy_dir(from, to)?;
    let sig = to.join("index.json.minisig");
    let mut text = std::fs::read_to_string(&sig).map_err(|e| e.to_string())?;
    text = text.replace("trusted comment", "trusted  comment");
    // A signature block whose bytes do not verify: flip one base64 character of the signature
    // line, keeping the comment lines.
    let mut out = String::new();
    for line in text.lines() {
        if line.starts_with("untrusted comment") || line.starts_with("trusted comment") {
            out.push_str(line);
        } else if line.len() > 10 {
            let mut chars: Vec<char> = line.chars().collect();
            if let Some(c) = chars.get_mut(10) {
                *c = if *c == 'A' { 'B' } else { 'A' };
            }
            out.extend(chars);
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    std::fs::write(&sig, out).map_err(|e| format!("{}: {e}", sig.display()))
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let entries = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let dest = to.join(entry.file_name());
        if path.is_dir() {
            copy_dir(&path, &dest)?;
        } else {
            std::fs::copy(&path, &dest).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    Ok(())
}

/// The install folder a shot runs against: two installed mods, their state rows (one
/// updatable, one with a previous version), the load list and the trust store.
fn prepare_install(
    dir: &Path,
    fixture: &Fixture,
    handover_kind: Option<&str>,
) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(dir);
    let layout = sf_modrepo::store::RepoLayout::new(dir);
    std::fs::create_dir_all(layout.mods_dir())
        .map_err(|e| format!("cannot make {}: {e}", layout.mods_dir().display()))?;
    let find = |id: &str, version: &str| -> Option<&(String, String, String, String)> {
        fixture
            .rows
            .iter()
            .find(|(row_id, row_version, ..)| row_id == id && row_version == version)
    };
    let repo_ref = RepoRef {
        id: fixture.repo.clone(),
        root_fingerprint: fixture.fingerprint.clone(),
        url: "https://example.invalid/".to_string(),
    };
    let mut state = RepoState::default();
    let mut list = LoadList::default();
    for (id, version, enabled, previous) in [
        ("greyfell_extended", "1.0.0", true, Some("0.9.0")),
        ("clean_ui", "0.9.0", true, None),
    ] {
        let Some((_, _, sha256, mod_hash)) = find(id, version) else {
            continue;
        };
        let package = fixture.dir.join(format!("{id}-{version}.ofpak"));
        let dest = layout.package_path(id);
        std::fs::copy(&package, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        state.mods.push(RepoMod {
            id: id.to_string(),
            version: ModVersion::parse(version).unwrap_or_default(),
            sha256: sha256.clone(),
            mod_hash: mod_hash.clone(),
            repo: Some(repo_ref.clone()),
            author_key: None,
            pinned: false,
            origin: StateOrigin::Repo,
            previous: previous.map(|version| sf_mod::PreviousMod {
                version: ModVersion::parse(version).unwrap_or_default(),
                sha256: "ab".repeat(32),
            }),
            hot: false,
        });
        list.entries.push(LoadEntry {
            id: id.to_string(),
            path: format!("mods/{id}.ofpak"),
            enabled,
        });
    }
    state.serial = 3;
    state.save(dir)?;
    list.write_atomic(dir)?;
    if let Some(kind) = handover_kind {
        let handover = handover_file(fixture, kind == "stale")?;
        std::fs::create_dir_all(layout.repo_dir())
            .map_err(|e| format!("cannot make {}: {e}", layout.repo_dir().display()))?;
        std::fs::write(layout.handover_path(), handover.to_json().as_bytes())
            .map_err(|e| format!("{}: {e}", layout.handover_path().display()))?;
    }
    Ok(())
}

/// The handover file the game would write: one missing mod, one at another version, one the
/// host has locally only (with a repository offer).
fn handover_file(fixture: &Fixture, stale: bool) -> Result<Handover, String> {
    let now = sf_install::unix_now();
    let created = if stale {
        now.saturating_sub(sf_mod::handover::HANDOVER_MAX_AGE_SECS + 3600)
    } else {
        now.saturating_sub(120)
    };
    let row = |id: &str, version: &str| {
        fixture
            .rows
            .iter()
            .find(|(row_id, row_version, ..)| row_id == id && row_version == version)
            .cloned()
    };
    let mut mods = Vec::new();
    for (id, version, with_repo) in [
        ("emberdeep_maps", "0.5.0", true),
        ("greyfell_extended", "1.1.0", false),
        ("host_only_campaign", "2.0.0", true),
    ] {
        let found = row(id, version);
        mods.push(HandoverMod {
            id: id.to_string(),
            version: ModVersion::parse(version).unwrap_or_default(),
            mod_hash: found
                .as_ref()
                .map(|(.., hash)| hash.clone())
                .unwrap_or_else(|| "0123456789abcdef".to_string()),
            sha256: found.as_ref().map(|(_, _, sha, _)| sha.clone()),
            repo: with_repo.then(|| RepoRef {
                id: "host_repo".to_string(),
                root_fingerprint: "cd".repeat(32),
                url: "https://example.invalid/index/".to_string(),
            }),
        });
    }
    Ok(Handover {
        created,
        game_version: env!("CARGO_PKG_VERSION").to_string(),
        reason: sf_mod::handover::HANDOVER_REASON_LAN_MISMATCH.to_string(),
        host: HandoverHost {
            name: "Greyfell host".to_string(),
            address: "192.168.1.20:4711".to_string(),
        },
        target: HandoverTarget {
            set_hash: "1111111111111111".to_string(),
            mods,
        },
        local_set_hash: "2222222222222222".to_string(),
        ret: HandoverReturn {
            action: sf_mod::handover::HANDOVER_RETURN_JOIN.to_string(),
            address: "192.168.1.20:4711".to_string(),
        },
    })
}

/// The setup binary of a profile under the target dir.
fn setup_exe(root: &Path, profile: Profile) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let dir = match profile {
        Profile::Release => "release",
        Profile::Dev => "debug",
    };
    target.join(dir).join(if cfg!(windows) {
        "openforce-setup.exe"
    } else {
        "openforce-setup"
    })
}

/// Build the setup with the fixture feature and return its path.
fn build(root: &Path, profile: Profile) -> Result<PathBuf, String> {
    let mut args: Vec<&str> = match profile {
        Profile::Release => vec!["build", "--release", "-p", "openforce-setup"],
        Profile::Dev => vec!["build", "-p", "openforce-setup"],
    };
    args.extend(["--features", "repo-fixture"]);
    let built = Command::new("cargo")
        .args(args)
        .current_dir(root)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !built {
        return Err("cannot build the setup".to_string());
    }
    let exe = setup_exe(root, profile);
    if !exe.is_file() {
        return Err(format!("the build left no {}", exe.display()));
    }
    Ok(exe)
}

/// Run the setup with a wall-clock limit; past it its process tree is killed (only the process
/// this run started).
fn run_limited(cmd: &mut Command, limit: Duration) -> Result<(String, String, bool), String> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start the setup: {e}"))?;
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = out_pipe.as_mut() {
            let _ = std::io::Read::read_to_end(pipe, &mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = err_pipe.as_mut() {
            let _ = std::io::Read::read_to_end(pipe, &mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(e) => return Err(format!("cannot wait for the setup: {e}")),
        }
        if started.elapsed() >= limit {
            #[cfg(windows)]
            {
                let _ = Command::new("taskkill")
                    .args(["/PID", &child.id().to_string(), "/T", "/F"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let stdout = out_reader.join().unwrap_or_default();
    let mut stderr = err_reader.join().unwrap_or_default();
    if status.is_none() {
        stderr = format!(
            "timed out after {:.0} s (killed)\n{stderr}",
            limit.as_secs_f64()
        );
    }
    Ok((stdout, stderr, status.is_some_and(|s| s.success())))
}

/// Play one shot. Returns the failures (empty: it passed).
fn play(
    root: &Path,
    exe: &Path,
    shot: &Shot,
    lines: &[Line],
    fixture: &Fixture,
    bad_fixture: Option<&Path>,
    force: bool,
) -> (Vec<String>, PathBuf) {
    let run_dir = runs_dir(root).join(&shot.name);
    if let Err(e) = std::fs::remove_dir_all(&run_dir) {
        if run_dir.exists() {
            return (
                vec![format!("cannot clear {}: {e}", run_dir.display())],
                run_dir,
            );
        }
    }
    if let Err(e) = std::fs::create_dir_all(&run_dir) {
        return (
            vec![format!("cannot make {}: {e}", run_dir.display())],
            run_dir,
        );
    }
    let install = run_dir.join("install");
    let handover = lines.iter().find_map(|line| match line {
        Line::Step(step) if step.starts_with("repo:tab:handover") => Some("fresh"),
        _ => None,
    });
    // The handover shots: a stale one when the file's age is what the shot proves.
    let handover_kind = if shot.name.contains("stale") {
        Some("stale")
    } else {
        handover
    };
    if let Err(e) = prepare_install(&install.join("sf1"), fixture, handover_kind) {
        return (vec![e], run_dir);
    }
    let fixture_dir = match bad_fixture {
        Some(bad) if shot.badsig => bad.to_path_buf(),
        _ => fixture.dir.clone(),
    };
    let script = script_of(lines);
    let frames = frame_count(lines);
    let mut command = Command::new(exe);
    command
        .current_dir(root)
        .arg("--mods")
        .arg("--location")
        .arg(&install)
        .arg("--config")
        .arg(run_dir.join("openforce.cfg"))
        .arg("--no-settings")
        .arg("--capture-dir")
        .arg(&run_dir)
        .arg("--frames")
        .arg(frames.to_string())
        .arg("--width")
        .arg(shot.window.0.to_string())
        .arg("--height")
        .arg(shot.window.1.to_string())
        .arg("--modrepo-fixture")
        .arg(&fixture_dir)
        .arg("--script")
        .arg(&script)
        .stdin(Stdio::null());
    if shot.game_running {
        command.env("OPENFORCE_GAME_RUNNING", "1");
    }
    let limit = shot.timeout + TIMEOUT_MARGIN;
    let played = {
        let _slot = sf_testkit::slots::take(&sf_testkit::slots::slot_home(root), 1, force);
        run_limited(&mut command, limit)
    };
    let (stdout, stderr, ok) = match played {
        Ok(done) => done,
        Err(e) => return (vec![e], run_dir),
    };
    let log = format!("{stdout}\n{stderr}");
    let _ = std::fs::write(run_dir.join("run.log"), &log);
    let mut failures = Vec::new();
    if !ok {
        failures.push(format!(
            "the setup ended with a failure (see {})",
            run_dir.join("run.log").display()
        ));
        if let Some(last) = stderr
            .lines()
            .rev()
            .find(|l| l.contains("openforce-setup: "))
        {
            failures.push(last.to_string());
        }
    }
    let captures = golden::run_captures(&run_dir);
    if captures.is_empty() {
        failures.push(format!(
            "no capture was written in {} (the script: {script})",
            run_dir.display()
        ));
    }
    // Every capture must be exactly the size the shot asked for: a DPI-scaled or clamped
    // surface would otherwise pass unnoticed (the first shots were 1650x1410 for 1100x940).
    for (key, path) in &captures {
        match png_size(path) {
            Ok((w, h)) if (w, h) == (shot.window.0, shot.window.1) => {}
            Ok((w, h)) => failures.push(format!(
                "{key}: the capture is {w}x{h}, the shot asks for {}x{}",
                shot.window.0, shot.window.1
            )),
            Err(e) => failures.push(format!("{key}: cannot read {}: {e}", path.display())),
        }
    }
    (failures, run_dir)
}

/// A PNG's pixel size, from its header.
fn png_size(path: &Path) -> Result<(u32, u32), String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .map_err(|e| e.to_string())?;
    let info = reader.info();
    Ok((info.width, info.height))
}

/// Whether a capture's sidecar marks it pending (a known visible defect: never approved).
fn read_sidecar_pending(dir: &Path, key: &str) -> bool {
    std::fs::read_to_string(dir.join(format!("{key}.json")))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value.get("pending").cloned())
        .is_some()
}

/// Compare (or approve) one shot's captures. Returns the number of failures.
fn check_captures(root: &Path, name: &str, run_dir: &Path, approve: bool) -> usize {
    let golden_root = golden_dir(root);
    if approve {
        // The game's references are stored downscaled (its golden module's 320-wide grid);
        // the setup's are the capture's own size, because a setup shot is judged on its text.
        let captures = golden::run_captures(run_dir);
        if captures.is_empty() {
            println!(
                "[setup-shots] FAIL {name}: no capture to approve in {}",
                run_dir.display()
            );
            return 1;
        }
        let dir = golden_root.join(name);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            println!("[setup-shots] FAIL {name}: approve: {e}");
            return 1;
        }
        // A reference no capture matches any more goes.
        let keep: Vec<&str> = captures.iter().map(|(k, _)| k.as_str()).collect();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                if path.extension().and_then(|x| x.to_str()) == Some("png") && !keep.contains(&stem)
                {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        let mut bad = 0;
        for (key, path) in &captures {
            if read_sidecar_pending(&dir, key) {
                println!("[setup-shots] PENDING {name}/{key}: not approved (its sidecar says why)");
                continue;
            }
            match golden::load_png(path) {
                Ok(mut img) => {
                    // The same 4-bit grid the comparison quantises the current capture to.
                    golden::quantise(&mut img);
                    let out = dir.join(format!("{key}.png"));
                    match golden::save_png(&out, &img) {
                        Ok(()) => {
                            println!("[setup-shots] approved {name}/{key} ({}x{})", img.w, img.h)
                        }
                        Err(e) => {
                            bad += 1;
                            println!("[setup-shots] FAIL {name}/{key}: {e}");
                        }
                    }
                }
                Err(e) => {
                    bad += 1;
                    println!("[setup-shots] FAIL {name}/{key}: {e}");
                }
            }
        }
        bad
    } else {
        let captures = golden::run_captures(run_dir);
        if captures.is_empty() {
            println!(
                "[setup-shots] FAIL {name}: the run wrote no capture in {}",
                run_dir.display()
            );
            return 1;
        }
        let fallback = golden::editor_regions();
        let mut bad = 0usize;
        let (mut ok, mut pending) = (0usize, 0usize);
        for (key, path) in &captures {
            match golden::check_capture_with(&golden_root, name, key, path, run_dir, &fallback) {
                golden::CaptureVerdict::Ok => {
                    ok += 1;
                    println!("[setup-shots] golden {name}/{key}: OK");
                }
                golden::CaptureVerdict::Pending(why) => {
                    pending += 1;
                    println!("[setup-shots] golden {name}/{key}: PENDING ({why})");
                }
                golden::CaptureVerdict::Ignored(why) => {
                    println!("[setup-shots] golden {name}/{key}: IGNORED ({why})");
                }
                golden::CaptureVerdict::Unapproved => {
                    bad += 1;
                    println!(
                        "[setup-shots] FAIL {name}/{key}: no approved reference (look at {}, \
                         then `cargo xtask setup-shots --approve {name}`)",
                        path.display()
                    );
                }
                golden::CaptureVerdict::Differs(regions, diff) => {
                    bad += 1;
                    let what: Vec<String> = regions.iter().map(|r| r.describe()).collect();
                    println!("[setup-shots] FAIL {name}/{key}: {}", what.join("; "));
                    if let Some(d) = diff {
                        println!("         diff: {}", d.display());
                    }
                }
                golden::CaptureVerdict::Error(e) => {
                    bad += 1;
                    println!("[setup-shots] FAIL {name}/{key}: {e}");
                }
            }
        }
        if ok > 0 {
            println!("[setup-shots] golden {name}: {ok} exact, {pending} pending");
        }
        bad
    }
}

/// The shot names `--only` selects, or every file in the folder.
fn names(root: &Path, only: Option<&str>) -> Vec<String> {
    let dir = shots_dir(root);
    let mut all: Vec<String> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("shot") {
                return None;
            }
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_string)
        })
        .collect();
    all.sort();
    let Some(only) = only else {
        return all;
    };
    let wanted: Vec<&str> = only
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    all.into_iter()
        .filter(|name| wanted.contains(&name.as_str()))
        .collect()
}

/// `cargo xtask setup-shots`: play the setup's shots, compare their captures.
pub fn run(root: &Path, options: Options<'_>) -> i32 {
    let selected = names(root, options.only);
    if selected.is_empty() {
        println!("[setup-shots] FAIL no shot matches");
        return 1;
    }
    if options.only.is_none()
        && options.approve.is_none()
        && scenarios::in_lane_worktree(root)
        && (std::env::var_os("OPENFORCE_FULL_SUITE").is_none())
    {
        println!(
            "[setup-shots] FAIL a lane plays only its own shots: pass --only <names>. The full \
             suite is the lead's (`docs/TESTING.md`)."
        );
        return 1;
    }
    let mut shots = Vec::new();
    for name in &selected {
        let path = shots_dir(root).join(format!("{name}.shot"));
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) => {
                println!(
                    "[setup-shots] FAIL {name}: cannot read {}: {e}",
                    path.display()
                );
                return 1;
            }
        };
        match parse(name, &text) {
            Ok((shot, lines)) => shots.push((shot, lines)),
            Err(e) => {
                println!("[setup-shots] FAIL {e}");
                return 1;
            }
        }
    }
    if options.list {
        for (shot, lines) in &shots {
            let captures = lines
                .iter()
                .filter(|l| matches!(l, Line::Capture(_)))
                .count();
            println!(
                "[setup-shots] {:<18} {:>9}  {captures} capture(s), {} frame(s){}",
                shot.name,
                format!("{}x{}", shot.window.0, shot.window.1),
                frame_count(lines),
                if shot.badsig { "  [badsig]" } else { "" }
            );
        }
        return 0;
    }
    if let Some(approve) = options.approve {
        let mut bad = 0usize;
        for (shot, _) in &shots {
            if approve != "all" && !approve.split(',').map(str::trim).any(|n| n == shot.name) {
                continue;
            }
            let run_dir = runs_dir(root).join(&shot.name);
            if !run_dir.is_dir() {
                println!(
                    "[setup-shots] FAIL {}: no run in {} (play it first)",
                    shot.name,
                    run_dir.display()
                );
                bad += 1;
                continue;
            }
            bad += check_captures(root, &shot.name, &run_dir, true);
        }
        return i32::from(bad > 0);
    }
    // The fixture is built once (or read back from the last build).
    let fixture_dir = runs_dir(root).join("fixture");
    let fixture = match build_fixture(&fixture_dir) {
        Ok(fixture) => fixture,
        Err(e) => {
            println!("[setup-shots] FAIL the fixture repository: {e}");
            return 1;
        }
    };
    let bad_fixture_dir = runs_dir(root).join("fixture-badsig");
    if let Err(e) = corrupt_fixture(&fixture.dir, &bad_fixture_dir) {
        println!("[setup-shots] FAIL the bad-signature fixture: {e}");
        return 1;
    }
    let mut exe = None;
    if !options.no_run {
        match build(root, options.profile) {
            Ok(path) => exe = Some(path),
            Err(e) => {
                println!("[setup-shots] FAIL {e}");
                return 1;
            }
        }
    }
    let mut rows: Vec<(String, bool, f64)> = Vec::new();
    for (shot, lines) in &shots {
        let started = Instant::now();
        let (failures, run_dir) = if options.no_run {
            let run_dir = runs_dir(root).join(&shot.name);
            if run_dir.is_dir() {
                (Vec::new(), run_dir)
            } else {
                (vec![format!("no run in {}", run_dir.display())], run_dir)
            }
        } else {
            play(
                root,
                exe.as_deref().unwrap_or(Path::new("openforce-setup")),
                shot,
                lines,
                &fixture,
                Some(&bad_fixture_dir),
                options.force,
            )
        };
        let failed = !failures.is_empty();
        let golden_bad = if options.compare && !failed {
            check_captures(root, &shot.name, &run_dir, false)
        } else {
            0
        };
        for line in &failures {
            println!("    {line}");
        }
        println!(
            "[setup-shots] {} {:<18} {:>6.1} s",
            if failed || golden_bad > 0 {
                "FAIL"
            } else {
                "PASS"
            },
            shot.name,
            started.elapsed().as_secs_f64()
        );
        rows.push((
            shot.name.clone(),
            failed || golden_bad > 0,
            started.elapsed().as_secs_f64(),
        ));
    }
    let failed: Vec<&str> = rows
        .iter()
        .filter(|(_, bad, _)| *bad)
        .map(|(name, ..)| name.as_str())
        .collect();
    let total: f64 = rows.iter().map(|(_, _, s)| *s).sum();
    println!(
        "[setup-shots] {} shot(s), {total:.1} s; captures and logs: {}",
        rows.len(),
        runs_dir(root).display()
    );
    if failed.is_empty() {
        println!("[setup-shots] OK");
        0
    } else {
        println!("[setup-shots] FAIL {}", failed.join(", "));
        1
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
# a comment
set window 1100x940
set timeout 60s
repo:tab:browse
wait:30
capture:browse
repo:install
";

    #[test]
    fn a_shot_keeps_its_settings_and_its_lines_in_order() {
        let (shot, lines) = parse("sample", SAMPLE).unwrap();
        assert_eq!(shot.window, (1100, 940));
        assert_eq!(shot.timeout, Duration::from_secs(60));
        assert!(!shot.badsig);
        assert_eq!(
            lines,
            vec![
                Line::Step("repo:tab:browse".to_string()),
                Line::Wait(30),
                Line::Capture("browse".to_string()),
                Line::Step("repo:install".to_string()),
            ]
        );
        // The script is the setup's own step text, in order.
        assert_eq!(
            script_of(&lines),
            "repo:tab:browse;wait:30;capture:browse;repo:install"
        );
        // The frames cover every step, the wait's frames and one at the end.
        assert_eq!(frame_count(&lines), 1 + 1 + 31 + 1 + 1 + 1);
    }

    #[test]
    fn a_bad_setting_or_line_is_refused() {
        assert!(parse("bad", "set colour red").is_err());
        assert!(parse("bad", "set fixture strange").is_err());
        assert!(parse("bad", "wait:many").is_err());
        assert!(parse("bad", "capture:").is_err());
    }
}

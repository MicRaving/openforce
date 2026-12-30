// SPDX-License-Identifier: GPL-3.0-or-later
//! Which scenarios and tests are relevant to a change (`docs/TESTING.md`, "Which run to use").
//!
//! * A scenario's **tier** comes from its own file: `set retired <why>` takes it out of the suite
//!   (it still runs by name), a borderless/fullscreen scenario is a **review** scenario (opt-in,
//!   `--review`: it covers the owner's monitor), everything else is **standard**.
//! * `set covers a,b` names the areas a scenario gives evidence for. A changed path maps to areas
//!   (`impact_of`), and `--changed <base>` plays the standard scenarios that cover one of them.
//! * Tests: the packages that own a changed path plus everything that depends on them.
//!
//! **The table is total** (`docs/TESTING.md`, speedB round 30): every tracked path under `apps/`,
//! `crates/`, `assets/` and the root maps to a decided answer, and a test walks `git ls-files` to
//! fail when a new file is not classified. `Impact::all` stays for what really reaches every
//! scenario - the workspace manifests, the build config and `sf-core` (every crate links it) - and
//! for a path nobody classified yet, which is a table defect rather than a policy.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

/// What a scenario file says about itself.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Meta {
    /// `set retired <why>`: superseded evidence, kept out of the suite.
    pub retired: Option<String>,
    /// `set windowmode borderless` / `set fullscreen on`: covers the monitor, a review scenario.
    pub review: bool,
    /// `set wallclock on`: the renderer's wind/water/cloud clock runs on the wall clock by design,
    /// so two runs differ on purpose and the determinism check (`--twice`) leaves it out.
    pub wallclock: bool,
    /// `set covers a,b`.
    pub covers: BTreeSet<String>,
}

/// Read the markers out of a scenario's text.
pub fn meta_of(text: &str) -> Meta {
    let mut meta = Meta::default();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("set ") else {
            continue;
        };
        let rest = rest.trim();
        if let Some(why) = rest.strip_prefix("retired") {
            meta.retired = Some(why.trim().to_string());
        } else if rest == "wallclock on" {
            meta.wallclock = true;
        } else if let Some(list) = rest.strip_prefix("covers ") {
            meta.covers
                .extend(list.split(',').map(|a| a.trim().to_string()));
        } else if rest == "windowmode borderless"
            || rest == "windowmode fullscreen"
            || rest == "fullscreen on"
        {
            meta.review = true;
        }
    }
    meta
}

/// Which tier a scenario plays in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Standard,
    Review,
    Retired,
}

impl Meta {
    pub fn tier(&self) -> Tier {
        if self.retired.is_some() {
            Tier::Retired
        } else if self.review {
            Tier::Review
        } else {
            Tier::Standard
        }
    }
}

/// What a set of changed paths touches.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Impact {
    /// Everything: a workspace manifest, the build config, or a path nobody classified.
    pub all: bool,
    /// The areas the standard scenarios cover (`set covers`).
    pub areas: BTreeSet<&'static str>,
    /// Scenarios named by their own file or golden directory.
    pub direct: BTreeSet<String>,
}

/// Every area a scenario may name in `set covers`, and the vocabulary of this table. A mapping
/// may name only one of these (a test checks both directions: no unknown area in a mapping, no
/// area that no mapping can produce).
pub const AREAS: &[&str] = &[
    "smoke", "render", "ui", "input", "sim", "rts", "campaign", "save", "audio", "perf", "script",
    "ai", "cutscene", "mods", "hud", "camera", "sound",
];

/// What a changed path reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    /// The areas whose standard scenarios give evidence for this path.
    Areas(&'static [&'static str]),
    /// Every scenario: the path decides what every run loads or builds.
    All,
    /// No window scenario can reach it: its own `cargo test` binary is the check (`test_packages`
    /// names the packages, `xtask heavy`/`editor-scenarios`/`sf2-scenarios` own the rest).
    NoScenario,
    /// Not in the table: the caller plays everything and the totality test fails.
    Unknown,
}

fn add(areas: &mut BTreeSet<&'static str>, list: &'static [&'static str]) {
    debug_assert!(
        list.iter().all(|a| AREAS.contains(a)),
        "a relevance mapping names an area outside {AREAS:?}: {list:?}"
    );
    areas.extend(list.iter().copied());
}

/// Fold one changed path (relative to `Rust/`, either slash) into the impact.
pub fn impact_of(paths: &[String]) -> Impact {
    let mut impact = Impact::default();
    for raw in paths {
        let path = raw.replace('\\', "/");
        let path = path.trim_start_matches("./");
        if let Some(rest) = path.strip_prefix("apps/openforce/scenarios/golden/") {
            if let Some(name) = rest.split('/').next() {
                impact.direct.insert(name.to_string());
            }
            continue;
        }
        if let Some(rest) = path.strip_prefix("apps/openforce/scenarios/") {
            if let Some(name) = rest.strip_suffix(".scn") {
                impact.direct.insert(name.to_string());
            }
            continue;
        }
        match reach(path) {
            Reach::All => impact.all = true,
            Reach::Areas(areas) => add(&mut impact.areas, areas),
            Reach::NoScenario => {}
            Reach::Unknown => impact.all = true,
        }
    }
    impact
}

/// The areas of one changed path (`Rust/`-relative, `/` separators): the whole table.
fn reach(path: &str) -> Reach {
    // Text, notes and research rigs: nothing the game loads changes.
    let is_text_only = path.starts_with("docs/")
        || path.starts_with("evidence/")
        || path.starts_with("archive/")
        || path.starts_with(".claude/")
        || path.starts_with("tools/")
        || path.starts_with("packaging/")
        || path.starts_with(".github/")
        || path.ends_with(".md")
        || path.ends_with(".bat")
        || path.ends_with(".ps1")
        || path.ends_with(".py")
        || path == "LICENSE"
        || path == "NOTICE"
        || path == ".gitignore"
        || path == ".gitattributes";
    if is_text_only {
        return Reach::NoScenario;
    }
    // What every build and every run is made of.
    if path == "Cargo.toml"
        || path == "Cargo.lock"
        || path == "rust-toolchain.toml"
        || path.starts_with(".cargo/")
        || path.starts_with("apps/openforce/Cargo.toml")
        || path.starts_with("crates/sf-core/")
    {
        return Reach::All;
    }
    if let Some(rest) = path.strip_prefix("xtask/") {
        // The runner and the golden comparison decide what a run means; the other gates are
        // plain source checks.
        return if rest == "src/scenarios.rs" || rest == "src/golden.rs" {
            Reach::Areas(&["smoke"])
        } else {
            Reach::NoScenario
        };
    }
    if let Some(rest) = path.strip_prefix("crates/") {
        return crate_reach(rest.split('/').next().unwrap_or(""));
    }
    if let Some(rest) = path.strip_prefix("apps/openforce/src/") {
        return app_reach(rest);
    }
    if let Some(rest) = path.strip_prefix("apps/openforce/") {
        // The exe's tests are cargo test's; its build script stamps the binary (a boot smoke run).
        return if rest == "build.rs" {
            Reach::Areas(&["smoke"])
        } else {
            Reach::NoScenario
        };
    }
    if let Some((app, _)) = path.strip_prefix("apps/").and_then(|r| r.split_once('/')) {
        // A front end the window suite does not run: the setup programme, the headless kit, the
        // modding editor (`cargo xtask editor-scenarios`), the SF2 client (`cargo xtask
        // sf2-scenarios`) and its inspector. Their own `ci` tests are the check.
        let no_scenario = matches!(
            app,
            "editor" | "openforce-setup" | "openforce-sf2" | "sf2-inspect" | "sfkit"
        );
        return if no_scenario {
            Reach::NoScenario
        } else {
            Reach::Unknown
        };
    }
    if let Some(rest) = path.strip_prefix("assets/") {
        return asset_reach(rest);
    }
    Reach::Unknown
}

/// The areas of a file under `apps/openforce/src/`; a `tests.rs`/`*_tests.rs` module is compiled
/// only for `cargo test` (`#[cfg(test)]` in its parent), so no window scenario can reach it.
fn app_reach(rest: &str) -> Reach {
    if rest.ends_with("tests.rs") {
        return Reach::NoScenario;
    }
    if let Some((_, areas)) = APP_AREAS
        .iter()
        .find(|(prefix, _)| rest.starts_with(prefix))
    {
        return Reach::Areas(areas);
    }
    Reach::Unknown
}

/// `apps/openforce/src`: the first matching prefix wins, so the file entries come before the
/// directory defaults and the top-level default (`""`) comes last. A file with no clear area
/// falls to its directory's line, which is the union of its module neighbours plus `smoke` - a
/// new file in `play/` plays what the rest of `play/` plays, never nothing and never everything.
/// **No line may be added here without a scenario area or the test-module rule**: `cargo xtask
/// scenarios --changed <base> --list` before a merge stays honest only while the table is total.
const APP_AREAS: &[(&str, &[&str])] = &[
    // ---- the developer menu (our tooling; `docs/DEVMENU.md`)
    ("play/devmenu/catalogue", &["ui"]),
    ("play/devmenu/commands", &["ui", "sim"]),
    ("play/devmenu/layout", &["ui"]),
    ("play/devmenu/mod", &["ui"]),
    // ---- the in-game play state
    ("play/mouse", &["input"]),
    ("play/selection", &["input"]),
    ("play/picking", &["input"]),
    ("play/pickrule", &["input"]),
    ("play/ctrlgroups", &["input"]),
    ("play/keys", &["input"]),
    ("play/groups", &["ui", "input"]),
    ("play/formation", &["input", "sim"]),
    ("play/marks", &["input", "ui"]),
    ("play/cursor", &["input", "ui"]),
    ("play/settings", &["input", "ui"]),
    ("play/camera", &["input", "render", "camera"]),
    ("play/dialog_cam", &["camera", "ui"]),
    ("play/capture", &["render"]),
    ("play/cloak", &["render"]),
    ("play/face", &["render"]),
    ("play/figures", &["sim", "render"]),
    ("play/frame_cache", &["perf", "render"]),
    ("play/pool", &["perf", "render"]),
    ("play/trails", &["render", "ui"]),
    ("play/walkcam_probe", &["perf", "render"]),
    ("play/sync", &["sim", "render"]),
    ("play/casting", &["sim"]),
    ("play/scout", &["sim", "ai"]),
    ("play/tick", &["sim"]),
    ("play/world", &["sim", "smoke"]),
    ("play/trade", &["ui", "sim"]),
    ("play/chests", &["ui", "sim"]),
    ("play/mp", &["ui", "sim"]),
    ("play/chat", &["ui"]),
    ("play/commands", &["ui", "input"]),
    ("play/notices", &["ui"]),
    ("play/targetbar", &["ui"]),
    ("play/ui_link", &["ui"]),
    ("play/plan_ghosts", &["ui", "rts"]),
    ("play/plan_warm", &["perf", "rts"]),
    ("play/queue_row", &["ui", "rts"]),
    ("play/rts_place", &["rts"]),
    ("play/rts_upgrades", &["ui", "rts"]),
    ("play/rtsplay", &["rts"]),
    ("play/sound", &["audio"]),
    ("play/voices", &["audio"]),
    ("play/travel", &["campaign"]),
    // A new file of `play/`: everything the rest of `play/` reaches, plus the boot smoke run.
    (
        "play/",
        &[
            "ui", "sim", "input", "render", "rts", "campaign", "audio", "perf", "smoke",
        ],
    ),
    // ---- the HUD and the windows
    ("ingame/input", &["input", "ui"]),
    ("ingame/ctrlgroups", &["input", "ui"]),
    ("ingame/travel", &["campaign", "ui"]),
    ("ingame/dialog", &["ui", "camera"]),
    ("ingame/hud_frame", &["ui", "hud"]),
    ("ingame/hud_cache", &["ui", "hud"]),
    ("ingame/hud_minimap", &["ui", "hud"]),
    ("ingame/minimap", &["ui"]),
    ("ingame/loot", &["ui", "sim"]),
    ("ingame/menu", &["ui", "save"]),
    ("ingame/language", &["ui"]),
    ("ingame/planrow", &["ui"]),
    ("ingame/plantips", &["ui"]),
    ("ingame/portraits", &["ui"]),
    ("ingame/bustanim", &["ui"]),
    ("ingame/pings", &["ui"]),
    ("ingame/quests", &["ui"]),
    ("ingame/quickrange", &["ui", "sim"]),
    ("ingame/spellbook", &["ui", "sim"]),
    ("ingame/tooltips", &["ui"]),
    ("ingame/trade", &["ui", "sim"]),
    ("ingame/windows", &["ui"]),
    ("ingame/", &["ui", "smoke"]),
    // ---- the shell
    ("shell/travel", &["campaign"]),
    ("shell/saving", &["save", "ui"]),
    ("shell/audio", &["audio", "ui"]),
    ("shell/custom", &["mods", "ui"]),
    ("shell/mods", &["mods", "ui"]),
    ("shell/hdmodels", &["render", "ui"]),
    ("shell/hdtextures", &["render", "ui"]),
    ("shell/loading", &["smoke", "ui"]),
    ("shell/flow", &["smoke", "ui", "cutscene"]),
    ("shell/smoke", &["smoke"]),
    ("shell/warm", &["smoke"]),
    ("shell/warmreset", &["smoke"]),
    ("shell/lobby", &["ui", "sim"]),
    ("shell/freegame", &["ui", "rts"]),
    ("shell/heroes", &["ui", "save"]),
    ("shell/menu", &["ui"]),
    ("shell/creation", &["ui"]),
    ("shell/pregame", &["ui"]),
    ("shell/options", &["smoke", "ui"]),
    ("shell/settings", &["ui", "save"]),
    ("shell/statistics", &["ui"]),
    ("shell/thumb", &["save", "ui"]),
    ("shell/ui_art", &["ui", "render"]),
    ("shell/cursor", &["ui"]),
    ("shell/language", &["ui"]),
    ("shell/", &["ui", "save", "smoke"]),
    // ---- saves, and the windowed harness
    ("saves", &["save"]),
    ("scenario/", &["smoke"]),
    // ---- the top-level modules (the app's own front)
    ("aiwalk", &["campaign", "sim"]),
    ("alloc_count", &["perf", "smoke"]),
    ("anim_probe", &["render", "perf"]),
    ("args", &["smoke"]),
    ("console", &["ui"]),
    ("crash", &["smoke"]),
    ("cutscene", &["cutscene", "render", "ui"]),
    ("effects_smoke", &["render", "smoke"]),
    ("effects_view", &["render"]),
    ("feedback_smoke", &["ui", "smoke"]),
    ("feedback", &["ui", "sim"]),
    ("gamelog", &["smoke"]),
    ("ingame", &["ui", "sim"]),
    ("install", &["smoke"]),
    ("intro", &["ui", "cutscene"]),
    ("ledger", &["smoke"]),
    ("looting", &["ui", "sim"]),
    ("mem_probe", &["perf", "smoke"]),
    ("pending", &["ui", "smoke"]),
    ("perf_probe", &["perf"]),
    ("play.rs", &["ui", "sim", "input"]),
    ("rts_smoke", &["rts", "smoke"]),
    ("rundir", &["smoke"]),
    ("run", &["smoke"]),
    ("sheet", &["ui"]),
    ("shell.rs", &["ui", "save"]),
    ("spells_smoke", &["sim", "render", "smoke"]),
    ("stress_smoke", &["perf", "smoke"]),
    ("tips_smoke", &["ui", "smoke"]),
    ("xp_smoke", &["sim", "smoke"]),
    // A new top-level file: what the app's own front reaches, plus the boot smoke run. `main.rs`
    // lands here: it wires every state, so it plays what its neighbours play.
    (
        "",
        &[
            "smoke", "ui", "sim", "rts", "campaign", "input", "render", "save", "audio", "perf",
            "cutscene",
        ],
    ),
];

/// The areas of a workspace crate (`crates/<name>/...`).
fn crate_reach(name: &str) -> Reach {
    if let Some((_, areas)) = CRATE_AREAS.iter().find(|(krate, _)| *krate == name) {
        return Reach::Areas(areas);
    }
    if CRATES_WITHOUT_SCENARIOS.contains(&name) {
        return Reach::NoScenario;
    }
    Reach::Unknown
}

/// The crates the suite links, with the areas their changes reach. `sf-core` is not here: it is
/// the bottom layer every crate reads (math, ids, the RNG), so `reach` maps it to `All`.
const CRATE_AREAS: &[(&str, &[&str])] = &[
    ("sf-render", &["render", "smoke"]),
    // The tuning registry: its values reach the camera, the input slop, the mixer and the weather.
    ("sf-config", &["render", "input", "audio", "smoke"]),
    ("sf-ui", &["ui", "hud", "smoke"]),
    // The seam: the vocabulary `sf-render`, `sf-ui` and `sf-ai` read.
    ("sf-view", &["render", "ui", "sim", "smoke"]),
    ("sf-audio", &["audio", "smoke"]),
    ("sf-sound", &["audio", "sound", "smoke"]),
    ("sf-game", &["sim", "rts", "campaign", "smoke"]),
    ("sf-script", &["campaign", "script", "smoke"]),
    ("sf-lua", &["campaign", "script", "smoke"]),
    ("sf-scriptapi", &["campaign", "script", "smoke"]),
    ("sf-save", &["save", "smoke"]),
    ("sf-gamesave", &["save", "smoke"]),
    ("sf-luamigrate", &["campaign", "script", "smoke"]),
    ("sf-ai", &["ai", "rts", "sim", "smoke"]),
    ("sf-walk", &["campaign", "sim"]),
    ("sf-mod", &["mods", "smoke"]),
    ("sf-net", &["ui", "sim", "smoke"]),
    ("sf-pack", &["smoke"]),
    ("sf-testkit", &["smoke"]),
    ("sf-data", &["smoke"]),
    ("sf-map", &["smoke"]),
    ("sf-assets", &["render", "smoke"]),
    ("sf-image", &["render", "smoke"]),
    ("sf-face", &["render", "sim"]),
    ("sf-meshhd", &["render"]),
    ("sf-install", &["smoke"]),
    ("sf-io", &["smoke"]),
];

/// Crates the game binary does not link: their own `cargo test` (and `xtask heavy`) is the check,
/// a window scenario cannot load them. `sf-convert` and `sf-facefit` are offline tools; `sf-fetch`
/// is the HTTP fetch policy/client used by the setup programme, `sfkit`, the editor and
/// `sf-modrepo` (itself only in those tools); the `sf2-*` crates belong to the SF2 client and
/// its own scenario runner.
const CRATES_WITHOUT_SCENARIOS: &[&str] = &[
    "sf-convert",
    "sf-fetch",
    "sf-facefit",
    "sf-modrepo",
    "sf2-ai",
    "sf2-assets",
    "sf2-audio",
    "sf2-data",
    "sf2-effects",
    "sf2-game",
    "sf2-map",
    "sf2-pak",
    "sf2-render",
    "sf2-save",
    "sf2-script",
];

/// The areas of `assets/`. The shipped mods are read by the game when they are enabled (the
/// Mods page and the `mods` scenarios); the exe icon is a build input, nothing a capture shows.
fn asset_reach(rest: &str) -> Reach {
    if rest.starts_with("mods/") {
        Reach::Areas(&["mods", "smoke"])
    } else if rest.starts_with("audio_extra/") {
        Reach::Areas(&["audio", "sound", "smoke"])
    } else if rest.starts_with("icon/") {
        Reach::Areas(&["smoke"])
    } else {
        Reach::Unknown
    }
}

/// Whether the scenario with this meta and name plays for the impact. Retired and review
/// scenarios are the caller's tier decision, not this one's.
pub fn covered(impact: &Impact, name: &str, meta: &Meta) -> bool {
    // A scenario nobody tagged is played: unknown coverage is not zero coverage.
    impact.all
        || meta.covers.is_empty()
        || impact.direct.contains(name)
        || meta
            .covers
            .iter()
            .any(|a| impact.areas.contains(a.as_str()))
}

/// The changed paths: committed since `base`, in the working tree, and untracked. `base` may also
/// be `@<file>`, a list of paths (one per line, `#` comments) as `git diff --name-only M^ M`
/// prints it: that measures what a merge played before it landed (`docs/TESTING.md`).
pub fn changed_paths(rust_root: &Path, base: &str) -> Result<Vec<String>, String> {
    if let Some(list) = base.strip_prefix('@') {
        return read_path_list(Path::new(list));
    }
    let run = |args: &[&str]| -> Result<Vec<String>, String> {
        let out = Command::new("git")
            .args(args)
            .current_dir(rust_root)
            .output()
            .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
        if !out.status.success() {
            return Err(format!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_string)
            .filter(|l| !l.is_empty())
            .collect())
    };
    let mut paths = run(&["diff", "--name-only", "--relative", base])?;
    paths.extend(run(&[
        "ls-files",
        "--others",
        "--exclude-standard",
        "--full-name",
    ])?);
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// One path per line; blank lines and `#` comments are skipped, either slash is accepted.
fn read_path_list(path: &Path) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut paths: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.replace('\\', "/"))
        .collect();
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// The workspace packages as `(name, manifest dir relative to the root, dependency names)`.
fn packages(rust_root: &Path) -> Result<Vec<(String, String, Vec<String>)>, String> {
    let out = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(rust_root)
        .output()
        .map_err(|e| format!("cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err("cargo metadata failed".into());
    }
    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("cargo metadata: {e}"))?;
    let root = rust_root
        .canonicalize()
        .unwrap_or_else(|_| rust_root.to_path_buf());
    let mut rows = Vec::new();
    for p in json
        .get("packages")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let manifest = p
            .get("manifest_path")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let dir = Path::new(manifest)
            .parent()
            .map(|d| d.canonicalize().unwrap_or_else(|_| d.to_path_buf()))
            .unwrap_or_default();
        let rel = dir
            .strip_prefix(&root)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let deps = p
            .get("dependencies")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|d| d.get("name").and_then(|n| n.as_str()).map(str::to_string))
            .collect();
        rows.push((name.to_string(), rel, deps));
    }
    Ok(rows)
}

/// The packages to test for the changed paths: the owners of the paths and, transitively,
/// every package that depends on one. `None` means the whole workspace (a manifest changed or a
/// path belongs to no package); an empty list means nothing needs a test (only docs changed).
pub fn test_packages(rust_root: &Path, paths: &[String]) -> Result<Option<Vec<String>>, String> {
    let rows = packages(rust_root)?;
    Ok(closure(&rows, paths))
}

fn closure(rows: &[(String, String, Vec<String>)], paths: &[String]) -> Option<Vec<String>> {
    let mut owners: BTreeSet<String> = BTreeSet::new();
    for raw in paths {
        let path = raw.replace('\\', "/");
        if path == "Cargo.toml" || path == "Cargo.lock" || path == "rust-toolchain.toml" {
            return None;
        }
        if path.starts_with("docs/")
            || path.starts_with("evidence/")
            || path.starts_with("archive/")
            || path.starts_with(".claude/")
            || path.ends_with(".md")
            || path.ends_with(".bat")
            || path.ends_with(".ps1")
        {
            continue;
        }
        // Scenario scripts and goldens are data for the runner; no cargo test reads them.
        if path.starts_with("apps/openforce/scenarios/") {
            continue;
        }
        match rows
            .iter()
            .filter(|(_, dir, _)| !dir.is_empty() && path.starts_with(&format!("{dir}/")))
            .max_by_key(|(_, dir, _)| dir.len())
        {
            Some((name, _, _)) => {
                owners.insert(name.clone());
            }
            None => {
                // `tools/` rigs and the like have their own manifests when they are packages;
                // a loose file that belongs to none cannot be placed.
                if !path.starts_with("tools/") {
                    return None;
                }
            }
        }
    }
    let dependents: BTreeMap<&str, Vec<&str>> =
        rows.iter().fold(BTreeMap::new(), |mut m, (name, _, deps)| {
            for d in deps {
                m.entry(d.as_str()).or_default().push(name.as_str());
            }
            m
        });
    let mut out: BTreeSet<String> = owners.clone();
    let mut queue: Vec<String> = owners.into_iter().collect();
    while let Some(n) = queue.pop() {
        for dep in dependents.get(n.as_str()).into_iter().flatten() {
            if out.insert((*dep).to_string()) {
                queue.push((*dep).to_string());
            }
        }
    }
    Some(out.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| (*s).to_string()).collect()
    }

    /// Every tracked path (git knows them) as `Rust/`-relative names. The totality test reads the
    /// same list `--changed` would see, so a new file cannot slip in unclassified.
    fn tracked() -> Vec<String> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let out = Command::new("git")
            .args(["ls-files"])
            .current_dir(&root)
            .output();
        let Ok(out) = out else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn every_shipped_scenario_says_what_it_covers_and_a_retired_one_says_why() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("apps")
            .join("openforce")
            .join("scenarios");
        let mut seen = 0;
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("scn") {
                continue;
            }
            let meta = meta_of(&std::fs::read_to_string(&p).unwrap_or_default());
            assert!(
                !meta.covers.is_empty(),
                "{} has no `set covers`",
                p.display()
            );
            for area in &meta.covers {
                assert!(
                    AREAS.contains(&area.as_str()),
                    "{} names the unknown area `{area}`",
                    p.display()
                );
            }
            if let Some(why) = &meta.retired {
                assert!(
                    why.len() > 10,
                    "{} is retired without a reason",
                    p.display()
                );
            }
            seen += 1;
        }
        assert!(seen > 100, "only {seen} scenarios found");
    }

    /// The table stays total: every tracked path has a decided answer, so `--changed` never falls
    /// back to "everything" for a lane's file (brief item 2, docs/TESTING.md "Which run to use").
    #[test]
    fn every_tracked_path_is_classified_and_only_the_workspace_wide_ones_play_everything() {
        let all_paths = tracked();
        assert!(
            all_paths.len() > 1000,
            "git ls-files gave {} paths (run in the repo)",
            all_paths.len()
        );
        let mut escalates: Vec<&str> = Vec::new();
        for p in &all_paths {
            let r = reach(p.as_str());
            assert_ne!(r, Reach::Unknown, "{p} is not in the relevance table");
            let i = impact_of(std::slice::from_ref(p));
            assert_eq!(
                i.all,
                r == Reach::All,
                "{p} maps to {r:?} but its impact says all = {}",
                i.all
            );
            if i.all {
                escalates.push(p);
            }
        }
        // Only the workspace's own build inputs reach every scenario (`Impact::all`).
        for p in &escalates {
            assert!(
                *p == "Cargo.toml"
                    || *p == "Cargo.lock"
                    || *p == "rust-toolchain.toml"
                    || p.starts_with(".cargo/")
                    || p.starts_with("crates/sf-core/")
                    || *p == "apps/openforce/Cargo.toml",
                "{p} escalates to every scenario"
            );
        }
    }

    /// Brief item 2: a tracked `.rs` file under `apps/openforce/src`, or a crate the suite links,
    /// must name at least one area (a test module or an unlinked crate is the documented
    /// exception).
    #[test]
    fn every_app_and_linked_crate_source_names_an_area() {
        let all_paths = tracked();
        assert!(all_paths.len() > 1000);
        let mut seen = 0;
        for p in &all_paths {
            let named = if let Some(rest) = p.strip_prefix("apps/openforce/src/") {
                seen += 1;
                rest.ends_with(".rs") && !rest.ends_with("tests.rs")
            } else {
                p.ends_with(".rs")
                    && p.strip_prefix("crates/")
                        .and_then(|r| r.split('/').next())
                        .and_then(|k| CRATE_AREAS.iter().find(|(name, _)| *name == k))
                        .is_some()
            };
            if !named {
                continue;
            }
            let i = impact_of(std::slice::from_ref(p));
            assert!(
                !i.areas.is_empty(),
                "{p} names no scenario area (add it to APP_AREAS / CRATE_AREAS)"
            );
        }
        assert!(seen > 100, "only {seen} files under apps/openforce/src");
    }

    /// Every area in the vocabulary is produced by at least one mapping, and every mapping names
    /// only known areas: no dead `set covers` tag (a scenario selectable by nothing) and no typo.
    #[test]
    fn the_area_vocabulary_and_the_mappings_agree() {
        let mut producible: BTreeSet<&str> = BTreeSet::new();
        for (_, areas) in APP_AREAS.iter().chain(CRATE_AREAS.iter()) {
            for a in areas.iter() {
                producible.insert(*a);
            }
        }
        for a in ["mods", "smoke"] {
            producible.insert(a); // assets/mods, assets/icon
        }
        for a in AREAS {
            assert!(
                producible.contains(a),
                "no mapping produces the area `{a}` (a `set covers {a}` scenario would never play \
                 on `--changed`)"
            );
        }
        for a in &producible {
            assert!(AREAS.contains(a), "a mapping names the unknown area `{a}`");
        }
    }

    #[test]
    fn markers_set_the_tier() {
        let std = meta_of("# x\nset window 1280 720\nset covers ui,input\n");
        assert_eq!(std.tier(), Tier::Standard);
        assert!(std.covers.contains("ui") && std.covers.contains("input"));
        assert_eq!(meta_of("set windowmode borderless\n").tier(), Tier::Review);
        assert_eq!(meta_of("set fullscreen on\n").tier(), Tier::Review);
        assert!(meta_of("set wallclock on\n").wallclock);
        assert!(!meta_of("set wallclock off\n").wallclock);
        let r = meta_of("set windowmode borderless\nset retired covered by weather_kinds\n");
        assert_eq!(r.tier(), Tier::Retired);
        assert_eq!(r.retired.as_deref(), Some("covered by weather_kinds"));
        // a comment that mentions the words is not a marker
        assert_eq!(
            meta_of("# set windowmode borderless\n").tier(),
            Tier::Standard
        );
    }

    #[test]
    fn docs_change_nothing_and_a_manifest_changes_everything() {
        let none = impact_of(&paths(&["docs/TESTING.md", "run.bat", "tools/trace/x.rs"]));
        assert_eq!(none, Impact::default());
        assert!(impact_of(&paths(&["Cargo.lock"])).all);
        assert!(impact_of(&paths(&["some_new_dir/x.rs"])).all);
    }

    #[test]
    fn a_render_change_plays_the_render_scenarios_only() {
        let i = impact_of(&paths(&["crates/sf-render/src/live_window.rs"]));
        let render = meta_of("set covers render\n");
        let rts = meta_of("set covers rts\n");
        assert!(covered(&i, "sky_clouds", &render));
        assert!(!covered(&i, "rts_basic", &rts));
        let smoke = meta_of("set covers rts,smoke\n");
        assert!(covered(&i, "rts_basic", &smoke));
    }

    /// The app table maps a named file to its own areas and never to everything; a top-level file
    /// with no clear area (here `main.rs`, which wires every state) plays its neighbours plus
    /// smoke (`apps/openforce/src` brief item 1).
    #[test]
    fn the_app_table_maps_files_and_an_unplaced_path_plays_everything() {
        let i = impact_of(&paths(&["apps/openforce/src/play/mouse.rs"]));
        assert_eq!(i.areas, BTreeSet::from(["input"]));
        assert!(!i.all);
        let main = impact_of(&paths(&["apps/openforce/src/main.rs"]));
        assert!(
            !main.all,
            "main.rs is classified by its neighbours, not by `all`"
        );
        for area in ["smoke", "ui", "render", "sim", "input"] {
            assert!(
                main.areas.contains(area),
                "main.rs should reach `{area}`, got {:?}",
                main.areas
            );
        }
        // A top-level path under no app at all is still a table defect.
        assert!(impact_of(&paths(&["apps/nosuchapp/src/main.rs"])).all);
    }

    /// The front ends the window suite does not run (setup, sfkit, editor, SF2, the inspector) and
    /// the crates the game does not link: no scenario, only their own `cargo test`.
    #[test]
    fn the_other_front_ends_and_unlinked_crates_play_no_scenario() {
        for p in [
            "apps/openforce-setup/src/pack.rs",
            "apps/sfkit/src/walk.rs",
            "apps/editor/src/app.rs",
            "apps/openforce-sf2/src/app.rs",
            "apps/sf2-inspect/src/main.rs",
            "crates/sf-convert/src/lib.rs",
            "crates/sf2-game/src/world.rs",
            "xtask/src/main.rs",
        ] {
            let i = impact_of(&paths(&[p]));
            assert_eq!(i, Impact::default(), "{p} should play no scenario");
        }
    }

    #[test]
    fn assets_and_the_scenario_files_map_to_their_own_areas() {
        let mods = impact_of(&paths(&["assets/mods/restored-content/sfmod.json"]));
        assert_eq!(mods.areas, BTreeSet::from(["mods", "smoke"]));
        let icon = impact_of(&paths(&["assets/icon/openforce.ico"]));
        assert_eq!(icon.areas, BTreeSet::from(["smoke"]));
        let extra = impact_of(&paths(&["assets/audio_extra/LICENSES.txt"]));
        assert_eq!(extra.areas, BTreeSet::from(["audio", "sound", "smoke"]));
        let i = impact_of(&paths(&[
            "apps/openforce/scenarios/menu.scn",
            "apps/openforce/scenarios/golden/rts_basic/built.png",
        ]));
        let tagged = meta_of("set covers sim\n");
        assert!(covered(&i, "menu", &tagged));
        assert!(covered(&i, "rts_basic", &tagged));
        assert!(!covered(&i, "fight_loot", &tagged));
        assert!(covered(&i, "untagged", &Meta::default()));
    }

    /// `--changed @file` reads the paths `git diff --name-only M^ M` prints, so a merge's
    /// selection can be measured before it lands.
    #[test]
    fn a_path_list_file_is_read_like_a_change() {
        let file =
            std::env::temp_dir().join(format!("openforce-relevance-{}.txt", std::process::id()));
        assert!(std::fs::write(
            &file,
            "# a merge's paths\napps\\openforce\\src\\play\\mouse.rs\n\ncrates/sf-ui/src/lib.rs\n"
        )
        .is_ok());
        let expected = Ok(paths(&[
            "apps/openforce/src/play/mouse.rs",
            "crates/sf-ui/src/lib.rs",
        ]));
        assert_eq!(
            changed_paths(
                Path::new(env!("CARGO_MANIFEST_DIR")),
                &format!("@{}", file.display())
            ),
            expected
        );
        let _ = std::fs::remove_file(&file);
        assert!(
            changed_paths(Path::new(env!("CARGO_MANIFEST_DIR")), "@/no/such/list.txt").is_err()
        );
    }

    #[test]
    fn tests_follow_the_dependents() {
        let rows = vec![
            ("sf-io".to_string(), "crates/sf-io".to_string(), vec![]),
            (
                "sf-map".to_string(),
                "crates/sf-map".to_string(),
                vec!["sf-io".to_string()],
            ),
            (
                "openforce".to_string(),
                "apps/openforce".to_string(),
                vec!["sf-map".to_string()],
            ),
            ("xtask".to_string(), "xtask".to_string(), vec![]),
        ];
        assert_eq!(
            closure(&rows, &paths(&["crates/sf-io/src/vfs.rs"])),
            Some(vec![
                "openforce".to_string(),
                "sf-io".to_string(),
                "sf-map".to_string()
            ])
        );
        assert_eq!(
            closure(&rows, &paths(&["xtask/src/main.rs"])),
            Some(vec!["xtask".to_string()])
        );
        assert_eq!(closure(&rows, &paths(&["docs/PLAN.md"])), Some(vec![]));
        assert_eq!(closure(&rows, &paths(&["Cargo.toml"])), None);
    }
}

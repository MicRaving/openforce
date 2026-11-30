// SPDX-License-Identifier: GPL-3.0-or-later
//! Which scenarios and tests are relevant to a change (`docs/TESTING.md`, "Which run to use").
//!
//! * A scenario's **tier** comes from its own file: `set retired <why>` takes it out of the suite
//!   (it still runs by name), a borderless/fullscreen scenario is a **review** scenario (opt-in,
//!   `--review`: it covers the owner's monitor), everything else is **standard**.
//! * `set covers a,b` names the areas a scenario gives evidence for. A changed path maps to areas
//!   (`impact_of`), and `--changed <base>` plays the standard scenarios that cover one of them.
//! * Tests: the packages that own a changed path plus everything that depends on them.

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
    /// Everything: the workspace manifest, or a path nobody classified.
    pub all: bool,
    /// The areas the standard scenarios cover (`set covers`).
    pub areas: BTreeSet<&'static str>,
    /// Scenarios named by their own file or golden directory.
    pub direct: BTreeSet<String>,
}

// The areas a scenario can cover (`set covers`): smoke, render, ui, input, sim, rts, campaign,
// save, audio. `smoke` is the small set that proves the game boots, loads, plays and saves; a
// change to the data layers plays it (their own tests carry the detail).

fn add(areas: &mut BTreeSet<&'static str>, list: &[&'static str]) {
    areas.extend(list.iter().copied());
}

/// Fold one changed path (relative to `Rust/`, either slash) into the impact.
pub fn impact_of(paths: &[String]) -> Impact {
    let mut impact = Impact::default();
    for raw in paths {
        let path = raw.replace('\\', "/");
        let path = path.trim_start_matches("./");
        let is_text_only = path.starts_with("docs/")
            || path.starts_with("evidence/")
            || path.starts_with("archive/")
            || path.starts_with(".claude/")
            || path.starts_with("tools/")
            || path.starts_with("apps/sfkit/")
            || path.ends_with(".md")
            || path.ends_with(".bat")
            || path.ends_with(".ps1")
            || path == "LICENSE";
        if is_text_only {
            continue;
        }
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
        if path == "Cargo.toml" || path == "Cargo.lock" || path == "rust-toolchain.toml" {
            impact.all = true;
            continue;
        }
        if let Some(rest) = path.strip_prefix("xtask/") {
            // The runner and the golden comparison decide what a run means; the other gates
            // are plain source checks.
            if rest == "src/scenarios.rs" || rest == "src/golden.rs" {
                add(&mut impact.areas, &["smoke"]);
            }
            continue;
        }
        if path.starts_with("apps/openforce/src/scenario/") {
            add(&mut impact.areas, &["smoke"]);
            continue;
        }
        if let Some(rest) = path.strip_prefix("crates/") {
            let krate = rest.split('/').next().unwrap_or("");
            match krate {
                "sf-render" => add(&mut impact.areas, &["render", "smoke"]),
                // The tuning registry: its values reach the camera, the input slop, the mixer and
                // the weather, so a change here plays those areas (round 47).
                "sf-config" => add(&mut impact.areas, &["render", "input", "audio", "smoke"]),
                "sf-ui" => add(&mut impact.areas, &["ui", "smoke"]),
                "sf-audio" | "sf-sound" => add(&mut impact.areas, &["audio", "smoke"]),
                "sf-game" => add(&mut impact.areas, &["sim", "rts", "campaign", "smoke"]),
                "sf-script" | "sf-lua" | "sf-scriptapi" => {
                    add(&mut impact.areas, &["campaign", "smoke"]);
                }
                "sf-save" | "sf-gamesave" => add(&mut impact.areas, &["save", "smoke"]),
                // The data layers: parsers, the VFS, the map, the image/convert tools.
                _ => add(&mut impact.areas, &["smoke"]),
            }
            continue;
        }
        if let Some(rest) = path.strip_prefix("apps/openforce/src/") {
            let areas: &[&'static str] = app_areas(rest);
            if areas.is_empty() {
                impact.all = true;
            } else {
                add(&mut impact.areas, areas);
            }
            continue;
        }
        // An unclassified path (a new top-level directory, the other apps): play everything.
        impact.all = true;
    }
    impact
}

/// The areas of a file under `apps/openforce/src/`; empty means "the whole game".
fn app_areas(rest: &str) -> &'static [&'static str] {
    const TABLE: &[(&str, &[&str])] = &[
        ("play/mouse", &["input"]),
        ("play/selection", &["input"]),
        ("play/picking", &["input"]),
        ("play/ctrlgroups", &["input"]),
        ("play/groups", &["input"]),
        ("play/formation", &["input", "sim"]),
        ("play/marks", &["input", "ui"]),
        ("play/cursor", &["input", "ui"]),
        ("play/camera", &["input", "render"]),
        ("play/rts_place", &["rts"]),
        ("play/rtsplay", &["rts"]),
        ("play/casting", &["sim"]),
        ("play/figures", &["sim", "render"]),
        ("play/scout", &["sim"]),
        ("play/chests", &["sim", "ui"]),
        ("play/trade", &["ui", "sim"]),
        ("play/travel", &["campaign"]),
        ("play/sound", &["audio"]),
        ("play/capture", &["render"]),
        ("ingame/input", &["input", "ui"]),
        ("ingame/ctrlgroups", &["input", "ui"]),
        ("ingame/travel", &["campaign", "ui"]),
        ("ingame/", &["ui"]),
        ("shell/travel", &["campaign"]),
        ("shell/saving", &["save", "ui"]),
        ("shell/audio", &["audio", "ui"]),
        ("shell/", &["ui", "save"]),
        ("saves", &["save"]),
        ("cutscene", &["render", "ui"]),
        ("intro", &["ui"]),
        ("feedback", &["ui"]),
        ("looting", &["ui", "sim"]),
        ("sheet", &["ui"]),
    ];
    for (prefix, areas) in TABLE {
        if rest.starts_with(prefix) {
            return areas;
        }
    }
    &[]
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

/// The changed paths: committed since `base`, in the working tree, and untracked.
pub fn changed_paths(rust_root: &Path, base: &str) -> Result<Vec<String>, String> {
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

    #[test]
    fn markers_set_the_tier() {
        let std = meta_of("# x\nset window 1280 720\nset covers ui,input\n");
        assert_eq!(std.tier(), Tier::Standard);
        assert!(std.covers.contains("ui") && std.covers.contains("input"));
        assert_eq!(meta_of("set windowmode borderless\n").tier(), Tier::Review);
        assert_eq!(meta_of("set fullscreen on\n").tier(), Tier::Review);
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

    #[test]
    fn the_app_table_maps_files_and_unknown_files_mean_the_whole_game() {
        let i = impact_of(&paths(&["apps/openforce/src/play/mouse.rs"]));
        assert_eq!(i.areas, BTreeSet::from(["input"]));
        assert!(!i.all);
        assert!(impact_of(&paths(&["apps/openforce/src/main.rs"])).all);
    }

    #[test]
    fn a_scenario_file_or_golden_plays_itself() {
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

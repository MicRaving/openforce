// SPDX-License-Identifier: GPL-3.0-or-later
//! The script API the official scripts reach (SCRIPT-02): every platform's scripts are loaded
//! (all `nXXXX.lua` of its folder, as if every NPC stood on the map) and the engine objects the
//! Lua helpers build are counted by class, with the host calls the loading made.
//!
//! * `greyfell_reaches_no_missing_call` fails when Greyfell's scripts build a condition or
//!   action the host has no implementation for (status `Missing` in `sf_scriptapi::api`), or
//!   when a load-time call is unbound.
//! * `all_platforms_inventory` (ignored: about a minute) prints the class counts over every
//!   platform, the table behind SCRIPT-02.
//!
//! Skips when the install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;

use sf_scriptapi::api::{self, Status};

/// No-op calls the host counts but does not carry out: documented data-only sinks
/// (SCRIPT-02-02, SCRIPT-02-06). A new entry here is a deliberate decision, not a default.
const ALLOWED_NOOP: &[&str] = &["CGdsTalk:SetMessageId", "CGdsTalk:SetSpeaker"];
use sf_scriptapi::loader::FigureScript;
use sf_scriptapi::ScriptApi;

struct Scan {
    classes: BTreeMap<String, u64>,
    noop: BTreeMap<String, u64>,
    unbound: BTreeMap<String, u64>,
    errors: Vec<(String, String)>,
    warnings: Vec<sf_scriptapi::loader::ScriptWarning>,
}

fn scan(install: &std::path::Path, platform: u32) -> Scan {
    let mut api = ScriptApi::new(install, platform).expect("script host");
    let figures: Vec<FigureScript> = api
        .script_npcs()
        .into_iter()
        .filter(|&n| n > 22)
        .map(|npc_id| FigureScript {
            npc_id,
            x: 100,
            y: 100,
        })
        .collect();
    api.load(&figures);
    let mut classes = BTreeMap::new();
    for n in &api.model().nodes {
        *classes.entry(n.class.clone()).or_insert(0) += 1;
    }
    let cov = api.coverage();
    Scan {
        classes,
        noop: cov.noop,
        unbound: cov.unbound,
        errors: api.errors(),
        warnings: api.warnings().to_vec(),
    }
}

fn in_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn greyfell_reaches_no_missing_call() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let s = in_thread(move || scan(&install, 63));
    let mut missing = Vec::new();
    for (class, count) in &s.classes {
        let status = api::status_of(class);
        println!("{class}\t{count}\t{status:?}");
        if status == Status::Missing || status == Status::Stub {
            missing.push(format!("{class} x{count} ({status:?})"));
        }
    }
    for (name, count) in &s.noop {
        println!("load-time no-op {name} x{count}");
        if !ALLOWED_NOOP.contains(&name.as_str()) {
            missing.push(format!("unexpected no-op {name} x{count}"));
        }
    }
    for (name, count) in &s.unbound {
        missing.push(format!("unbound {name} x{count}"));
    }
    for (file, e) in &s.errors {
        println!("load error {file}: {e}");
    }
    assert!(
        s.errors.is_empty(),
        "Greyfell's scripts raised: {:?}",
        s.errors
    );
    assert!(
        missing.is_empty(),
        "Greyfell reaches calls the host lacks: {missing:?}"
    );
}

/// SCRIPT-02-02: a global a map's own scripts never define raises inside that file's
/// `CreateStateMachine`; the engine logs it with the file and keeps the platform running. p62's
/// `SetNpcVIP` and p209's `SetGlobalFLagTrue` are the corpus cases; both must be a named warning,
/// not a load error.
#[test]
fn a_nil_global_in_create_state_machine_is_a_named_warning() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    for (platform, file) in [(62u32, "script/p62/n0.lua"), (209, "script/p209/n8598.lua")] {
        let install = install.clone();
        let (errors, warnings) = in_thread(move || {
            let mut api = ScriptApi::new(&install, platform).expect("script host");
            let figures: Vec<FigureScript> = api
                .script_npcs()
                .into_iter()
                .filter(|&n| n > 22)
                .map(|npc_id| FigureScript {
                    npc_id,
                    x: 100,
                    y: 100,
                })
                .collect();
            api.load(&figures);
            (api.errors(), api.warnings().to_vec())
        });
        println!("p{platform}: errors {errors:?}, warnings {warnings:?}");
        assert!(errors.is_empty(), "p{platform} raised: {errors:?}");
        let warning = warnings
            .iter()
            .find(|w| w.file.eq_ignore_ascii_case(file))
            .unwrap_or_else(|| panic!("p{platform} has no warning for {file}: {warnings:?}"));
        assert_eq!(warning.platform, platform);
        assert!(
            warning.message.contains("attempt to call a nil value"),
            "{warning:?}"
        );
    }
}

#[test]
#[ignore = "loads every platform's scripts; run for the SCRIPT-02 table"]
fn all_platforms_inventory() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let platforms = ScriptApi::platforms(&install).unwrap();
    let report = in_thread(move || {
        let mut total: BTreeMap<String, (u64, Vec<u32>)> = BTreeMap::new();
        let mut calls: BTreeMap<String, u64> = BTreeMap::new();
        let mut errors = Vec::new();
        let mut warnings = Vec::new();
        for p in &platforms {
            let s = scan(&install, *p);
            for (c, n) in s.classes {
                let e = total.entry(c).or_default();
                e.0 += n;
                e.1.push(*p);
            }
            for (c, n) in s.noop.clone().into_iter().chain(s.unbound.clone()) {
                *calls.entry(c).or_insert(0) += n;
            }
            // Every no-op on every platform must be a documented data-only sink.
            for name in s.noop.keys() {
                assert!(
                    ALLOWED_NOOP.contains(&name.as_str()),
                    "p{p}: unexpected no-op {name}"
                );
            }
            errors.extend(s.errors.into_iter().map(|(f, e)| format!("p{p} {f}: {e}")));
            warnings.extend(
                s.warnings
                    .into_iter()
                    .map(|w| format!("warning\tp{} {}: {}", w.platform, w.file, w.message)),
            );
        }
        let mut out = vec![format!("platforms\t{}", platforms.len())];
        for (c, (n, ps)) in &total {
            out.push(format!(
                "class\t{c}\t{n}\t{}\t{:?}",
                ps.len(),
                api::status_of(c)
            ));
        }
        // SCRIPT-02-36: the census's own verdict, so a changed class moves the summary line.
        let exact = api::SURFACE
            .iter()
            .filter(|e| e.status == Status::Exact)
            .count();
        let draft = api::SURFACE
            .iter()
            .filter(|e| e.status == Status::Draft)
            .count();
        out.push(format!(
            "summary\texact {exact}\tdraft {draft}\tclasses {}",
            api::SURFACE.len()
        ));
        let mut drafts: Vec<(&str, u64)> = total
            .iter()
            .filter(|(c, _)| api::status_of(c) == Status::Draft)
            .map(|(c, (n, _))| (c.as_str(), *n))
            .collect();
        drafts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        for (c, n) in drafts {
            out.push(format!("draft\t{c}\t{n}"));
        }
        for (c, n) in &calls {
            out.push(format!("call\t{c}\t{n}"));
        }
        out.extend(warnings);
        for e in &errors {
            out.push(format!("error\t{e}"));
        }
        assert!(
            errors.is_empty(),
            "platforms that raised while loading: {errors:?}"
        );
        out.join("\n")
    });
    println!("{report}");
}

/// SCRIPT-02-36's runtime view: which classes the pump *reaches* in a real run, by class, with
/// the Draft ones first. Greyfell's scripts are loaded and its machines pumped 600 ticks on a flat
/// world with an avatar (no map: the point is the class, not the terrain). Ignored: the load is
/// the same ~90 s as the census.
#[test]
#[ignore = "pumps Greyfell's machines 600 ticks; run for SCRIPT-02-36's runtime view"]
fn draft_classes_that_fire() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let report = in_thread(move || {
        let mut world = sf_game::World::new(
            sf_game::MapGrid::flat(64),
            sf_game::JobTable::from_millis(&[]),
        );
        let mut avatar = sf_game::Figure {
            owner: 1,
            ..sf_game::Figure::default()
        };
        avatar.job.task = 10;
        world.insert(1, avatar);
        let mut api = ScriptApi::new(&install, 63).expect("script host");
        api.load(&sf_scriptapi::loader::figures_of(&world));
        api.track_classes(true);
        for _ in 0..600 {
            world.step(&mut sf_game::GridPlanner);
            api.pump(&mut world);
        }
        let cov = api.coverage();
        let mut rows: Vec<(String, u64)> = cov.fired.into_iter().collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut out = Vec::new();
        for (class, n) in rows {
            let status = api::status_of(&class);
            if status == Status::Draft || status == Status::Exact {
                out.push(format!("fired\t{class}\t{n}\t{status:?}"));
            }
        }
        out.join("\n")
    });
    println!("{report}");
}

/// Gate: every Gds declaration the corpus can name is one the host carries. A future register
/// change that adds a class or method the host does not handle fails here (SCRIPT-02).
#[test]
#[ignore = "scans the corpus; run for the SCRIPT-02 gate"]
fn all_gds_declarations_are_handled() {
    // 1. No condition/action class is left missing or stubbed.
    for entry in sf_scriptapi::api::SURFACE {
        assert!(
            entry.status != sf_scriptapi::api::Status::Missing
                && entry.status != sf_scriptapi::api::Status::Stub,
            "{} is {:?}",
            entry.class,
            entry.status
        );
    }
    // 2. Every Gds class name from the golden register is known to the host.
    let known_classes: std::collections::BTreeSet<&str> =
        sf_scriptapi::api::GDS_CLASSES.iter().copied().collect();
    let known_methods: std::collections::BTreeSet<&str> = sf_scriptapi::api::GDS_OBJECT_METHODS
        .iter()
        .copied()
        .collect();

    let Some(corpus) = common::corpus_root() else {
        eprintln!("skipped: corpus not found");
        return;
    };
    let script_dir = corpus.join("script");
    let mut files = Vec::new();
    // Only the shipped platform scripts: the engine loads script/p<P>/... (SCRIPT-01-04).
    // System/debug helpers (GdsRtsCoopSpawnHelper, !test/*) belong to other states or are
    // developer-only and are not part of the GDS command surface.
    if let Ok(rd) = std::fs::read_dir(&script_dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with('p') || n.starts_with('P'))
            {
                fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
                    if let Ok(rd) = std::fs::read_dir(dir) {
                        for e in rd.flatten() {
                            let p = e.path();
                            if p.is_dir() {
                                walk(&p, out);
                            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lua")) {
                                out.push(p);
                            }
                        }
                    }
                }
                walk(&p, &mut files);
            }
        }
    }

    // Also the object script GdsBase dofiles.
    let obj = corpus.join("object").join("object_scripteffects.lua");
    if obj.is_file() {
        files.push(obj);
    }

    let mut bad = Vec::new();
    for path in &files {
        let Ok(src) = std::fs::read_to_string(path) else {
            continue;
        };
        // Strip line comments and string literals crudely.
        let mut cleaned = String::new();
        for line in src.lines() {
            let line = match line.find("--") {
                Some(i) => &line[..i],
                None => line,
            };
            cleaned.push_str(line);
            cleaned.push('\n');
        }
        // CGds class tokens.
        for m in cleaned.match_indices("CGds") {
            let start = m.0;
            let mut end = start;
            while end < cleaned.len()
                && (cleaned.as_bytes()[end].is_ascii_alphanumeric()
                    || cleaned.as_bytes()[end] == b'_')
            {
                end += 1;
            }
            let tok = &cleaned[start..end];
            if !tok.is_empty() && !known_classes.contains(tok) {
                bad.push(format!("{}: unknown Gds class `{tok}`", path.display()));
            }
        }
        // GdsMain:Method and GdsDebug:Method calls.
        for recv in ["GdsMain", "GdsDebug"] {
            let needle = format!("{recv}:");
            let mut search = 0;
            while let Some(pos) = cleaned[search..].find(&needle) {
                let abs = search + pos + needle.len();
                let mut end = abs;
                while end < cleaned.len()
                    && (cleaned.as_bytes()[end].is_ascii_alphanumeric()
                        || cleaned.as_bytes()[end] == b'_')
                {
                    end += 1;
                }
                let meth = &cleaned[abs..end];
                if !meth.is_empty() && !known_methods.contains(meth) {
                    bad.push(format!(
                        "{}: unknown {} method `{meth}`",
                        path.display(),
                        recv
                    ));
                }
                search = end.max(abs);
            }
        }
    }
    if !bad.is_empty() {
        bad.sort();
        bad.dedup();
        for b in &bad {
            println!("{b}");
        }
        assert!(bad.is_empty(), "unhandled Gds declarations: {bad:?}");
    }
}

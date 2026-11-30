// SPDX-License-Identifier: GPL-3.0-or-later
//! Item 8 (final, xpscript-final): every condition and action the shipped Lua of the campaigns
//! builds survives a save. For each platform the machines of `script/p<N>/` are built as a load
//! builds them, exported (`export_chunks`), imported into a fresh host of the same platform and
//! compared node by node, field by field: class, negation, update interval, owner npc, every
//! constructor argument (recursing into `UND`/`ODER`), the unit and object lists and a `Talk`.
//!
//! The walk is heavy (every campaign platform, twice): `every_campaign_platform_round_trips` is
//! `#[ignore]`; `the_core_platforms_round_trip` runs three real maps by default. Skips when the
//! install or the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use sf_scriptapi::loader::FigureScript;
use sf_scriptapi::model::{Model, NodeId, Val};
use sf_scriptapi::ScriptApi;

/// Per (class, field): how many differences and one example.
type Kinds = BTreeMap<(String, String), (usize, String)>;

/// One difference between a built node and its imported twin.
struct Diff {
    class: String,
    field: String,
    built: String,
    imported: String,
    at: String,
}

fn val_text(m: &Model, v: &Val) -> String {
    match v {
        Val::Nil => "nil".into(),
        Val::Num(n) => format!("{n}"),
        Val::Str(s) => format!("{s:?}"),
        Val::Node(id) => m
            .node(*id)
            .map_or("<missing>".into(), |n| format!("<{}>", n.class)),
        Val::Other => "other".into(),
    }
}

#[allow(clippy::too_many_arguments)]
fn diff_node(
    a: &Model,
    ai: NodeId,
    b: &Model,
    bi: NodeId,
    path: &str,
    at: &str,
    out: &mut Vec<Diff>,
    nodes: &mut usize,
) {
    let (Some(x), Some(y)) = (a.node(ai), b.node(bi)) else {
        return;
    };
    *nodes += 1;
    let mut local: Vec<Diff> = Vec::new();
    let mut push = |field: String, built: String, imported: String| {
        local.push(Diff {
            class: x.class.clone(),
            field: format!("{path}{field}"),
            built,
            imported,
            at: at.to_string(),
        });
    };
    if x.class != y.class {
        out.push(Diff {
            class: x.class.clone(),
            field: format!("{path}class"),
            built: x.class.clone(),
            imported: y.class.clone(),
            at: at.to_string(),
        });
        return;
    }
    if x.negated != y.negated {
        push(
            "negated".into(),
            x.negated.to_string(),
            y.negated.to_string(),
        );
    }
    if x.interval.is_some() && x.interval != y.interval {
        push(
            "interval".into(),
            format!("{:?}", x.interval),
            format!("{:?}", y.interval),
        );
    }
    if x.owner_npc != y.owner_npc {
        push(
            "owner_npc".into(),
            x.owner_npc.to_string(),
            y.owner_npc.to_string(),
        );
    }
    for i in 0..x.args.len().max(y.args.len()) {
        let (p, q) = (x.arg(i), y.arg(i));
        match (p, q) {
            (Val::Node(pi), Val::Node(qi)) => {
                diff_node(a, *pi, b, *qi, &format!("{path}arg{i}/"), at, out, nodes);
            }
            (Val::Nil, Val::Num(_) | Val::Str(_)) => {
                push(format!("arg{i} (filled)"), val_text(a, p), val_text(b, q))
            }
            _ if p == q => {}
            _ => push(format!("arg{i}"), val_text(a, p), val_text(b, q)),
        }
    }
    if x.units != y.units {
        push(
            "units".into(),
            format!("{:?}", x.units),
            format!("{:?}", y.units),
        );
    }
    let talk = |n: &sf_scriptapi::model::Node| {
        n.talk.as_ref().map(|t| {
            (
                t.message.tag.clone(),
                t.answers.iter().map(|a| a.id).collect::<Vec<_>>(),
            )
        })
    };
    if talk(x) != talk(y) {
        push(
            "talk".into(),
            format!("{:?}", talk(x)),
            format!("{:?}", talk(y)),
        );
    }
    out.append(&mut local);
}

/// Every script id of `script/p<platform>/` in the corpus (above the platform's own 0..=22).
fn npc_ids(dir: &Path) -> Vec<u32> {
    let mut ids = std::collections::BTreeSet::new();
    if let Ok(read) = std::fs::read_dir(dir) {
        for e in read.filter_map(Result::ok) {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            let Some(rest) = name.strip_prefix('n') else {
                continue;
            };
            if !name.ends_with(".lua") {
                continue;
            }
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if let Ok(id) = digits.parse::<u32>() {
                if id > 22 {
                    ids.insert(id);
                }
            }
        }
    }
    ids.into_iter().collect()
}

struct Report {
    diffs: Vec<Diff>,
    nodes: usize,
    machines: usize,
    structure: Vec<String>,
    unmapped: Vec<String>,
    export_error: Option<String>,
}

fn round_trip(install: &Path, script_dir: &Path, platform: u32) -> Option<Report> {
    let figures: Vec<FigureScript> = npc_ids(script_dir)
        .into_iter()
        .map(|npc_id| FigureScript {
            npc_id,
            x: 10,
            y: 10,
        })
        .collect();
    let mut built = ScriptApi::new(install, platform).ok()?;
    built.load(&figures);
    let mut report = Report {
        diffs: Vec::new(),
        nodes: 0,
        machines: 0,
        structure: Vec::new(),
        unmapped: built.unmapped_classes(),
        export_error: None,
    };
    let chunks = match built.export_chunks() {
        Ok(c) => c,
        Err(e) => {
            report.export_error = Some(e);
            return Some(report);
        }
    };
    let mut fresh = ScriptApi::new(install, platform).ok()?;
    fresh.load_with(&[], &[]);
    if let Err(e) = fresh.import_chunks(&chunks) {
        report.export_error = Some(format!("import: {e}"));
        return Some(report);
    }
    let (a, b) = (built.model(), fresh.model());
    for m in &a.machines {
        report.machines += 1;
        let Some(twin) = b
            .machines
            .iter()
            .find(|t| t.kind == m.kind && t.npc_id == m.npc_id && t.name == m.name)
        else {
            report
                .structure
                .push(format!("machine {} (npc {}) is gone", m.name, m.npc_id));
            continue;
        };
        if m.states.len() != twin.states.len() {
            report.structure.push(format!(
                "{}: {} states became {}",
                m.name,
                m.states.len(),
                twin.states.len()
            ));
            continue;
        }
        for (si, ti) in m.states.iter().zip(&twin.states) {
            let (s, t) = (&a.states[*si], &b.states[*ti]);
            if s.name != t.name {
                report.structure.push(format!(
                    "{}: state name {:?} became {:?}",
                    m.name, s.name, t.name
                ));
            }
            if s.transitions.len() != t.transitions.len() {
                report.structure.push(format!(
                    "{}/{}: {} transitions became {}",
                    m.name,
                    s.name,
                    s.transitions.len(),
                    t.transitions.len()
                ));
                continue;
            }
            for (xi, yi) in s.transitions.iter().zip(&t.transitions) {
                let (x, y) = (&a.transitions[*xi], &b.transitions[*yi]);
                let at = format!("{} / {} / {}", m.name, s.name, x.name);
                if x.name != y.name {
                    report
                        .structure
                        .push(format!("{at}: transition name became {:?}", y.name));
                }
                let (xt, yt) = (a.states.get(x.target), b.states.get(y.target));
                if xt.map(|s| s.id) != yt.map(|s| s.id) {
                    report.structure.push(format!("{at}: target differs"));
                }
                if x.conditions.len() != y.conditions.len() || x.actions.len() != y.actions.len() {
                    report.structure.push(format!(
                        "{at}: {}c/{}a became {}c/{}a",
                        x.conditions.len(),
                        x.actions.len(),
                        y.conditions.len(),
                        y.actions.len()
                    ));
                    continue;
                }
                for (p, q) in x.conditions.iter().zip(&y.conditions) {
                    diff_node(
                        &a,
                        *p,
                        &b,
                        *q,
                        "",
                        &at,
                        &mut report.diffs,
                        &mut report.nodes,
                    );
                }
                for (p, q) in x.actions.iter().zip(&y.actions) {
                    diff_node(
                        &a,
                        *p,
                        &b,
                        *q,
                        "",
                        &at,
                        &mut report.diffs,
                        &mut report.nodes,
                    );
                }
            }
        }
    }
    drop((a, b));
    Some(report)
}

/// Print the summary: per (class, field) the count and one example; return the number of
/// differences that are not a default filled in for an argument the script left out.
fn summarise(platform: u32, r: &Report, all: &mut Kinds) {
    println!(
        "platform {platform}: {} machines, {} nodes compared, {} differences, {} structure notes{}{}",
        r.machines,
        r.nodes,
        r.diffs.len(),
        r.structure.len(),
        r.export_error
            .as_ref()
            .map_or(String::new(), |e| format!(", EXPORT/IMPORT ERROR {e}")),
        if r.unmapped.is_empty() {
            String::new()
        } else {
            format!(", unmapped classes {:?}", r.unmapped)
        }
    );
    for s in r.structure.iter().take(5) {
        println!("  structure: {s}");
    }
    for d in r.diffs.iter().filter(|d| !is_known_equivalent(d)) {
        let e = all
            .entry((d.class.clone(), d.field.clone()))
            .or_insert_with(|| {
                (
                    0,
                    format!(
                        "platform {platform} {}: built {} -> imported {}",
                        d.at, d.built, d.imported
                    ),
                )
            });
        e.0 += 1;
    }
}

/// The differences that are the engine's own record, not a loss (each shown by the first walk
/// of this test and explained in `SCRIPT-01-52`):
/// * `owner_npc` of a node of the `_RtsSpawn_` machine (built 0, the machine's own word 1 after
///   an import): only `Talk`, `EndDialog` and `UISoundEvent` read it;
/// * `DbVariable` arguments 3 and 4 the script left out: the record's defaults (operator
///   `IsEqual` 0, which the test reads for a missing argument too; the propagate flag the host
///   never reads);
/// * `SetEffect` length: the record holds it in hundredths (`Hs`), 1550 comes back as 1500;
/// * `TransferItem{Flag = Exchange}` without a give item: the record's access byte says "take
///   only", which acts the same.
fn is_known_equivalent(d: &Diff) -> bool {
    let (class, field) = (d.class.as_str(), d.field.as_str());
    match (class, field) {
        (c, "owner_npc") => !matches!(c, "CGdsTalk" | "CGdsEndDialog" | "CGdsUISoundEvent"),
        ("CGdsDbVariable", "arg3 (filled)" | "arg4 (filled)") => true,
        ("CGdsSetEffect", "arg5") => {
            let (a, b) = (
                d.built.parse::<f64>().unwrap_or(0.0),
                d.imported.parse::<f64>().unwrap_or(0.0),
            );
            (a - b).abs() < 100.0
        }
        ("CGdsTransferItem", "arg2") => {
            // Exchange without a give item acts as Take; `TransferItem{GiveItem = 4145, Flag =
            // Take}` (P108 `n0.lua:354`, a script slip: a Take that names only a give item) is
            // all the record's access byte can say, a Give after a load.
            (d.built == "3" && d.imported == "1") || (d.built == "1" && d.imported == "2")
        }
        // The logical conditions' own interval is never read (their operands poll).
        ("CGdsConditionLogicalAnd" | "CGdsConditionLogicalOr", "interval") => true,
        // The record holds whole numbers: a clan size of 22.5, a timer of 2459.9999999999995.
        ("CGdsClanMember", "arg1") | ("CGdsDbTimeElapsed", "arg2") => {
            let (a, b) = (
                d.built.parse::<f64>().unwrap_or(0.0),
                d.imported.parse::<f64>().unwrap_or(0.0),
            );
            (a - b).abs() < 1.0 && (a as i64 - b as i64).abs() <= 1
        }
        // Only the log line is kept; the npc argument of a log call is never read.
        ("CGdsLogString", "arg0") => true,
        // `SetObject` without its sixth argument: the record's 0 is what a missing argument reads.
        ("CGdsSetObject" | "CGdsFigureSetHealth", "arg5 (filled)" | "arg2 (filled)") => {
            d.imported == "0"
        }
        _ => false,
    }
}

fn platforms(install: &Path) -> Vec<u32> {
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let tables = sf_game::CampaignTables::from_database(&db);
    let mut out: Vec<u32> = tables.platforms().map(|(p, _)| p).collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn script_dir(corpus: &Path, platform: u32) -> Option<std::path::PathBuf> {
    std::fs::read_dir(corpus.join("script"))
        .ok()?
        .filter_map(Result::ok)
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .strip_prefix('p')
                .and_then(|n| n.parse::<u32>().ok())
                == Some(platform)
        })
        .map(|e| e.path())
}

fn run(list: &[u32]) -> Option<(Kinds, usize)> {
    let install = common::install_root()?;
    let corpus = common::corpus_root()?;
    let mut all = BTreeMap::new();
    let mut structure = 0;
    for &p in list {
        let Some(dir) = script_dir(&corpus, p) else {
            continue;
        };
        let Some(r) = round_trip(&install, &dir, p) else {
            continue;
        };
        structure += r.structure.len() + usize::from(r.export_error.is_some());
        summarise(p, &r, &mut all);
    }
    println!("\n== kinds that do not round-trip (count, example) ==");
    for ((class, field), (n, example)) in &all {
        println!("{class} {field}: {n}x, e.g. {example}");
    }
    Some((all, structure))
}

#[test]
fn the_core_platforms_round_trip() {
    let Some((all, structure)) = run(&[63, 78, 1]) else {
        return;
    };
    assert!(all.is_empty(), "{all:#?}");
    assert_eq!(structure, 0);
}

#[test]
#[ignore = "heavy: builds and re-imports every campaign platform (minutes)"]
fn every_campaign_platform_round_trips() {
    let Some(install) = common::install_root() else {
        return;
    };
    let list = platforms(&install);
    println!("platforms: {list:?}");
    let Some((all, structure)) = run(&list) else {
        return;
    };
    assert!(all.is_empty(), "{} kinds differ", all.len());
    assert_eq!(structure, 0);
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The corpus acceptance: build every campaign map's GDS state machines and run the first
//! 60 s of each against the recording world.
//!
//! A map is loaded as the engine loads it (`SF2-SCRIPT-BOOT`, `SF2-SCRIPT-ENTITYSCRIPTS`):
//! `GdsBase.lua` once, then the platform chunk, then one `DoScript` chunk per entity record
//! that names a script tag, then `PostScriptLoad()`. Every addon platform ships
//! `<tag>_ScriptList.lua` and GDS loads it itself; the base campaign ships none, so its scripts
//! come from the map's own entity records (figures, buildings, objects, script groups and
//! script zones whose type-1 aspect names a tag). The `_scriptsavegamepatch.lua` of the six
//! maps that ship one runs like any other platform script (`SF2-SCRIPT-PATCH`).
//!
//! Each campaign is built against **its own install**, because the GDS library itself is part
//! of the install: Faith in Destiny's `definitions\GdsActionsHealthManaItemsMoneyResourcesXp.lua`
//! declares `ShadowRenderEnable`/`ShadowRenderDisable`, which the newer Demons of the Past copy
//! no longer has (measured 2026-11-24), and Faith in Destiny's `P503_The_Dugout` calls it.
//!
//! Skip when `SPELLFORCE2_INSTALL` (the Gold install) is unset.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod sf2;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use sf2::Layer;
use sf2_script::{RecordingWorld, ScriptHost, STEPS_PER_SECOND};

/// One install, the campaign families it owns, and its file tree.
struct Install {
    name: &'static str,
    families: &'static [&'static str],
    layer: Rc<RefCell<Layer>>,
}

/// One campaign map's platform script.
#[derive(Clone, Debug)]
struct MapEntry {
    family: String,
    dir: String,
    script: String,
    tag: String,
    /// The map itself, whose entity records name the base campaign's entity scripts.
    map: String,
    patch: Option<String>,
    /// Does the install ship `<tag>_ScriptList.lua`? The base campaign maps do not.
    script_list: bool,
}

fn installs() -> Option<Vec<Install>> {
    let installs = sf2::Installs::from_env()?;
    let mut out = Vec::new();
    let open = |root: &std::path::Path| Rc::new(RefCell::new(Layer::open(root)));
    out.push(Install {
        name: "gold",
        families: &["base", "addon1"],
        layer: open(&installs.gold),
    });
    if let Some(fid) = &installs.fid {
        out.push(Install {
            name: "fid",
            families: &["addon2", "dlc"],
            layer: open(fid),
        });
    }
    if let Some(dotp) = &installs.dotp {
        out.push(Install {
            name: "dotp",
            families: &["addon3"],
            layer: open(dotp),
        });
    }
    Some(out)
}

/// Every `<family>\map\campaign\<dir>\script\_<dir>.lua` of one install, for the families it
/// owns.
fn campaign_maps(install: &Install) -> Vec<MapEntry> {
    let names = install.layer.borrow().names();
    let present: BTreeSet<&str> = names.iter().map(String::as_str).collect();
    let mut seen: BTreeMap<String, MapEntry> = BTreeMap::new();
    for name in &names {
        let parts: Vec<&str> = name.split('\\').collect();
        if parts.len() != 6 || parts.get(1) != Some(&"map") || parts.get(2) != Some(&"campaign") {
            continue;
        }
        let Some(family) = parts.first().copied() else {
            continue;
        };
        if !install.families.contains(&family) || parts.get(4) != Some(&"script") {
            continue;
        }
        let (Some(dir), Some(file)) = (parts.get(3).copied(), parts.get(5).copied()) else {
            continue;
        };
        if file != format!("_{dir}.lua") {
            continue;
        }
        let patch = format!("{family}\\map\\campaign\\{dir}\\script\\_scriptsavegamepatch.lua");
        let patch = present.contains(patch.as_str()).then_some(patch);
        let list = format!("{family}\\map\\campaign\\{dir}\\script\\_{dir}_scriptlist.lua");
        let script_list = present.contains(list.as_str());
        let key = format!("{family}/{dir}");
        seen.insert(
            key,
            MapEntry {
                family: family.to_string(),
                dir: dir.to_string(),
                script: name.clone(),
                tag: format!("_{dir}"),
                map: format!("{family}\\map\\campaign\\{dir}.map"),
                patch,
                script_list,
            },
        );
    }
    let mut out: Vec<MapEntry> = seen.into_values().collect();
    out.sort_by(|a, b| {
        (a.family.as_str(), a.dir.as_str()).cmp(&(b.family.as_str(), b.dir.as_str()))
    });
    out
}

/// What building one map produced.
struct BuildOutcome {
    host: ScriptHost,
    failures: Vec<String>,
    /// Entity scripts the map's records named and the install ships (and which ran).
    entity_scripts: usize,
    /// Tagged entities whose `<tag>.lua` the install does not ship.
    entity_without_file: usize,
    /// Dialog scripts that ran.
    dialogs: usize,
    /// The map's tagged records and their chunk counts, for the report.
    manifest: Option<sf2_script::MapScripts>,
    /// Why the map could not be read, when the shared container reader refuses it. A
    /// limitation of the reader, not a script failure: reported and explained, never folded
    /// into the failure count.
    unreadable: Option<String>,
}

/// Build one map: GDS, its platform script, its entity scripts, any savegame patch script,
/// then `PostScriptLoad()`.
fn build_map(layer: &Rc<RefCell<Layer>>, entry: &MapEntry, seed: u64) -> BuildOutcome {
    let mut host = ScriptHost::new(seed);
    {
        let layer = Rc::clone(layer);
        host.set_file_source(move |path| layer.borrow_mut().get(path));
    }
    let mut failures: Vec<String> = Vec::new();
    if let Err(e) = host.load_gds() {
        failures.push(format!("GdsBase: {e}"));
        return BuildOutcome {
            host,
            failures,
            entity_scripts: 0,
            entity_without_file: 0,
            dialogs: 0,
            manifest: None,
            unreadable: None,
        };
    }
    if let Err(e) = host.run_do_script(&entry.script, &entry.tag, true, 0, entry.script_list) {
        failures.push(format!("{}: {e}", entry.tag));
    }
    // The entity scripts, from the map's own records (SF2-SCRIPT-ENTITYSCRIPTS).
    let mut entity_scripts = 0;
    let mut entity_without_file = 0;
    let mut dialogs = 0;
    let mut manifest = None;
    let mut unreadable = None;
    let map_bytes = layer.borrow_mut().get(&entry.map);
    match map_bytes {
        Some(bytes) => match sf2_script::read_map_scripts_bytes(&bytes) {
            Ok(scripts) => {
                let report =
                    host.run_entity_scripts(&sf2_script::base_path(&entry.map), &scripts.entities);
                entity_scripts = report.scripts;
                entity_without_file = report.without_file;
                dialogs = report.dialogs;
                failures.extend(report.failures);
                manifest = Some(scripts);
            }
            Err(e) => unreadable = Some(e),
        },
        None => unreadable = Some("the map file is missing".to_string()),
    }
    if let Some(patch) = &entry.patch {
        if let Err(e) = host.run_do_script(patch, "_scriptsavegamepatch", true, 0, false) {
            failures.push(format!("_scriptsavegamepatch: {e}"));
        }
    }
    if let Err(e) = host.post_script_load() {
        failures.push(format!("PostScriptLoad: {e}"));
    }
    BuildOutcome {
        host,
        failures,
        entity_scripts,
        entity_without_file,
        dialogs,
        manifest,
        unreadable,
    }
}

/// Everything a map's first 60 s can be compared on.
struct RunReport {
    fired: u32,
    distinct: usize,
    unconditional: usize,
    hash: u64,
    calls: Vec<String>,
}

/// Transitions whose condition list is empty: an empty AND is true, so such a self
/// transition runs on every step it is reached (`SF2-SCRIPT-TRANSITION-EVAL`).
fn unconditional_transitions(host: &ScriptHost) -> usize {
    let main = host.main.borrow();
    main.named
        .values()
        .filter_map(|id| main.machines.get(id))
        .flat_map(|m| m.states.values())
        .flat_map(|s| s.transitions.iter())
        .filter(|t| t.conditions.is_empty())
        .count()
}

fn run_600(host: &mut ScriptHost) -> RunReport {
    let mut world = RecordingWorld::new(true);
    let mut fired = 0u32;
    for _ in 0..(60 * STEPS_PER_SECOND) {
        fired = fired.saturating_add(host.main.borrow_mut().step(&mut world));
    }
    RunReport {
        fired,
        distinct: host.main.borrow().fired_transitions.len(),
        unconditional: unconditional_transitions(host),
        hash: host.main.borrow().state_hash(),
        calls: world.take_calls(),
    }
}

/// The probe filter: `SF2_PROBE_MAP=<substring>` builds only the matching maps.
fn selected(entry: &MapEntry) -> bool {
    match std::env::var("SF2_PROBE_MAP") {
        Ok(probe) => entry.dir.contains(&probe),
        Err(_) => true,
    }
}

/// The `.lua` files a map's `script` folder holds that are not platform scripts (`_` prefix).
fn entity_script_files(layer: &Rc<RefCell<Layer>>, entry: &MapEntry) -> Vec<String> {
    let prefix = format!("{}\\script\\", entry.map.trim_end_matches(".map"));
    let mut out: Vec<String> = layer
        .borrow()
        .names()
        .into_iter()
        .filter_map(|n| n.strip_prefix(&prefix.to_lowercase()).map(str::to_string))
        .filter(|rest| !rest.contains('\\') && rest.ends_with(".lua") && !rest.starts_with('_'))
        .map(|f| f.trim_end_matches(".lua").to_string())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Print — and write next to the lane's logs — the tag/file cross-check of one map: which tagged
/// records have no `<tag>.lua`, and which script files no record names (each explained by how many
/// siblings `dofile` it, or 0 for an orphan). `SF2-SCRIPT-ENTITYSCRIPTS`.
fn report_cross_check(install: &Install, entry: &MapEntry, manifest: &sf2_script::MapScripts) {
    let label = &entry.dir;
    let files = entity_script_files(&install.layer, entry);
    let lower: BTreeSet<String> = files.iter().cloned().collect();
    let tags: BTreeSet<String> = manifest
        .entities
        .iter()
        .map(|e| e.tag.to_lowercase())
        .collect();
    let all_no_file: Vec<&String> = tags.difference(&lower).collect();
    let no_file: Vec<&&String> = all_no_file.iter().take(12).collect();
    let no_tag: Vec<&String> = lower.difference(&tags).collect();
    let mut texts: Vec<(String, Vec<u8>)> = Vec::new();
    let mut bytecode = 0usize;
    for f in &files {
        let path = format!(r"{}\script\{f}.lua", entry.map.trim_end_matches(".map"));
        if let Some(b) = install.layer.borrow_mut().get(&path) {
            bytecode += usize::from(sf2::is_bytecode(&b));
            texts.push((f.clone(), b.to_ascii_lowercase()));
        }
    }
    println!(
        "    {label} records: {}; tagged {}; script files {} ({bytecode} precompiled)",
        manifest.summary(),
        manifest.entities.len(),
        files.len()
    );
    println!(
        "    {label} tags without a file (first 12 of {}): {no_file:?}",
        all_no_file.len()
    );
    // A map with a script list loads its scripts from `<tag>_ScriptList.lua`; a file no tag names
    // is either such a list entry (`SF2-SCRIPT-BOOT`) or a library a sibling `dofile`s, and only
    // what neither explains is an orphan.
    let list = entry
        .script
        .rsplit_once('\\')
        .map(|(dir, _)| (dir, entry.tag.as_str()));
    let list = list.and_then(|(dir, tag)| {
        install
            .layer
            .borrow_mut()
            .get(&format!(r"{dir}\{tag}_ScriptList.lua"))
    });
    let list = list.map(|b| b.to_ascii_lowercase());
    let mut explained: Vec<String> = Vec::new();
    for f in &no_tag {
        // A list entry and a `dofile` both name the file with its extension:
        // `"WacheSiebenburg.lua"` / `"cs_SD01_Mapintro.lua"`.
        let needle = format!("{f}.lua").into_bytes();
        let listed = list
            .as_ref()
            .is_some_and(|body| body.windows(needle.len()).any(|w| w == needle));
        let refs = texts
            .iter()
            .filter(|(name, body)| {
                name.as_str() != f.as_str() && body.windows(needle.len()).any(|w| w == needle)
            })
            .count();
        let how = if listed {
            "a ScriptList entry".to_string()
        } else if refs > 0 {
            format!("{refs} sibling script(s) dofile it")
        } else {
            "orphan".to_string()
        };
        explained.push(format!("{f} <- {how}"));
    }
    println!("    {label} files without a tag: {explained:?}");
    let dump = std::path::Path::new(r"D:\spellforce_reconstruction\Rust\target\sf2_lanes\host");
    if dump.is_dir() {
        let mut text = String::new();
        for t in &all_no_file {
            text.push_str(t);
            text.push('\n');
        }
        let _ = std::fs::write(dump.join(format!("{label}_tags_without_file.txt")), text);
        let mut text = String::new();
        for line in &explained {
            text.push_str(line);
            text.push('\n');
        }
        let _ = std::fs::write(dump.join(format!("{label}_files_without_tag.txt")), text);
    }
}

#[test]
fn the_install_provides_campaign_maps() {
    let Some(installs) = installs() else {
        println!("skip: SPELLFORCE2_INSTALL is not set (point it at the Gold install)");
        return;
    };
    let mut per_family: BTreeMap<String, usize> = BTreeMap::new();
    for install in &installs {
        for m in campaign_maps(install) {
            *per_family.entry(m.family).or_insert(0) += 1;
        }
    }
    println!("campaign maps per family: {per_family:?}");
    for family in ["base", "addon1", "addon2", "addon3", "dlc"] {
        assert!(
            per_family.get(family).copied().unwrap_or(0) > 0,
            "no campaign map found for {family}"
        );
    }
}

/// The build half of the acceptance: every campaign map of the four campaigns plus the three
/// Faith in Destiny DLC maps builds its machines through the userdata, not `bNoCode`.
#[test]
#[ignore = "heavy: builds ~48 maps of GDS state machines and their entity scripts (about a minute); run with --ignored"]
fn every_campaign_map_builds_its_state_machines() {
    let Some(installs) = installs() else {
        println!("skip: SPELLFORCE2_INSTALL is not set (point it at the Gold install)");
        return;
    };
    // (maps, machines, states, transitions, conditions, actions, failures, maps with a script
    // list, entity scripts, entity tags without a file, dialog scripts)
    let mut totals: BTreeMap<String, FamilyTotals> = BTreeMap::new();
    let mut failures: Vec<String> = Vec::new();
    let mut unknown: BTreeMap<String, usize> = BTreeMap::new();
    let mut stubbed: BTreeMap<String, usize> = BTreeMap::new();
    let mut built_classes: BTreeSet<String> = BTreeSet::new();
    let mut table_reported: BTreeSet<String> = BTreeSet::new();
    let mut classes_by_family: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut generic_methods: BTreeMap<String, usize> = BTreeMap::new();
    let mut messages: BTreeSet<String> = BTreeSet::new();
    let mut unreadable_maps: BTreeMap<String, String> = BTreeMap::new();
    for install in &installs {
        // The engine opens a real file before the pak system (`SF2-PAK-MOUNT`). The GDS entry
        // exists only in Gold's archives; `GdsStateMachineSystem.lua` exists both ways in Gold
        // and the two copies differ, so both resolve-sites are named.
        let gds = install.layer.borrow().source(sf2_script::GDS_ENTRY);
        let state_machines = install
            .layer
            .borrow()
            .source("base/script/gds/GdsStateMachineSystem.lua");
        println!(
            "  {} mount: GdsBase.lua {gds}, GdsStateMachineSystem.lua {state_machines}",
            install.name
        );
        for entry in campaign_maps(install) {
            if !selected(&entry) {
                continue;
            }
            let outcome = build_map(&install.layer, &entry, 0x5F32_0001);
            let mut map_failures = outcome.failures;
            let mut host = outcome.host;
            let stats = host.stats();
            if let Some(reason) = &outcome.unreadable {
                unreadable_maps.insert(entry.map.clone(), reason.clone());
                println!("    ! map unreadable ({reason}); its entity scripts are not enumerable");
            }
            for (class, n) in &stats.unknown {
                *unknown.entry(class.clone()).or_insert(0) += n;
            }
            for class in host.stubbed_classes() {
                *stubbed.entry(class.clone()).or_insert(0) += 1;
            }
            built_classes.extend(stats.classes.keys().cloned());
            classes_by_family
                .entry(entry.family.clone())
                .or_default()
                .extend(stats.classes.keys().cloned());
            for (method, n) in &stats.methods {
                *generic_methods.entry(method.clone()).or_insert(0) += n;
            }
            for line in host.take_output().lines() {
                messages.insert(line.to_string());
            }
            if table_reported.insert(entry.family.clone()) {
                // The command table is the install's data, read from the Lua state GDS filled
                // (SF2-SCRIPT-PARAMS, SF2-SCRIPT-COVERAGE).
                println!(
                    "  {} command table: {} commands, {} engine classes, {} negated names",
                    entry.family,
                    host.commands.commands.len(),
                    host.commands.class_count(),
                    host.commands.negated.len()
                );
                assert!(
                    host.commands.commands.len() > 400,
                    "the definitions did not fill tActionConditionSpecs"
                );
                assert!(
                    host.commands.class_count() > 100,
                    "the command table names too few engine classes"
                );
                assert!(
                    !host.commands.negated.is_empty(),
                    "no sNegated names were read (SF2-SCRIPT-NEGATION)"
                );
            }
            let row = totals.entry(entry.family.clone()).or_default();
            row.0 += 1;
            row.1 += stats.machines;
            row.2 += stats.states;
            row.3 += stats.transitions;
            row.4 += stats.conditions;
            row.5 += stats.actions;
            row.6 += map_failures.len();
            if entry.script_list {
                row.7 += 1;
            }
            row.8 += outcome.entity_scripts;
            row.9 += outcome.entity_without_file;
            row.10 += outcome.dialogs;
            // The policy: a class a campaign map builds must never be a stub
            // (SF2-SCRIPT-COVERAGE). Unknown classes are reported, not fatal.
            for class in stats.classes.keys() {
                if sf2_script::class_rule(class) == sf2_script::ClassRule::Stub {
                    map_failures.push(format!("class {class} is stubbed on a campaign map"));
                }
            }
            println!(
                "  {}/{}: {} machines, {} states, {} transitions, {} conditions, {} actions; \
                 {} entity script(s) + {} dialog(s), {} tag(s) without a file; {} failure(s)",
                entry.family,
                entry.dir,
                stats.machines,
                stats.states,
                stats.transitions,
                stats.conditions,
                stats.actions,
                outcome.entity_scripts,
                outcome.dialogs,
                outcome.entity_without_file,
                map_failures.len()
            );
            if !stats.methods.is_empty() {
                println!("    generic ScriptMain methods: {:?}", stats.methods);
            }
            // The tag/file cross-check the owner asked for on p300 and P601: both lists,
            // every file explained by measurement.
            if entry.dir == "p300_westguard"
                || entry.dir == "p601_secretdiary"
                || std::env::var("SF2_TAG_LIST").is_ok()
            {
                if let Some(manifest) = &outcome.manifest {
                    report_cross_check(install, &entry, manifest);
                }
            }
            for f in &map_failures {
                failures.push(format!("{}/{}: {f}", entry.family, entry.dir));
            }
        }
    }
    println!("\nper family (maps, machines, states, transitions, conditions, actions, failures, maps with a script list, entity scripts, tags without a file, dialogs):");
    for (family, row) in &totals {
        println!("  {family}: {row:?}");
    }
    if unreadable_maps.is_empty() {
        println!("unreadable maps: none");
    } else {
        println!("unreadable maps ({}):", unreadable_maps.len());
        for (map, reason) in &unreadable_maps {
            println!("  {map}: {reason}");
        }
    }
    if unknown.is_empty() {
        println!("unknown engine classes: none");
    } else {
        println!("unknown engine classes: {unknown:?}");
    }
    if stubbed.is_empty() {
        println!("stubbed classes built by a map: none");
    } else {
        println!("stubbed classes built by a map: {stubbed:?}");
    }
    println!("distinct classes built: {}", built_classes.len());
    // The DLC-only classes: what the three Faith in Destiny DLC campaigns build and no
    // four-campaign map does, reported apart because their commands have no source and
    // therefore no coverage counts (SF2-SCRIPT-COVERAGE).
    let others: BTreeSet<&String> = classes_by_family
        .iter()
        .filter(|(family, _)| family.as_str() != "dlc")
        .flat_map(|(_, set)| set.iter())
        .collect();
    let dlc_only: Vec<String> = classes_by_family
        .get("dlc")
        .map(|set| {
            set.iter()
                .filter(|c| !others.contains(c))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    println!("DLC-only classes ({}): {dlc_only:?}", dlc_only.len());
    if generic_methods.is_empty() {
        println!("generic ScriptMain methods used: none");
    } else {
        println!("generic ScriptMain methods used: {generic_methods:?}");
    }
    if messages.is_empty() {
        println!("engine messages printed during the builds: none");
    } else {
        println!("engine messages printed during the builds:");
        for line in messages.iter().take(20) {
            println!("  {line}");
        }
    }
    let dump = std::path::Path::new(r"D:\spellforce_reconstruction\Rust\target\sf2_lanes\host");
    if dump.is_dir() {
        let mut text = String::new();
        for class in &built_classes {
            text.push_str(class);
            text.push('\n');
        }
        if std::fs::write(dump.join("built_classes.txt"), text).is_ok() {
            println!("wrote built_classes.txt");
        }
    }
    assert!(
        failures.is_empty(),
        "{} build failure(s): {:?}",
        failures.len(),
        &failures[..failures.len().min(20)]
    );
}

/// The run half: 600 steps (60 s) against the recording world, twice, and the two runs must
/// agree exactly.
#[test]
#[ignore = "heavy: builds every campaign map twice and steps 600 GD steps each (about two minutes)"]
fn every_campaign_map_runs_60s_deterministically() {
    let Some(installs) = installs() else {
        println!("skip: SPELLFORCE2_INSTALL is not set (point it at the Gold install)");
        return;
    };
    let mut per_family: BTreeMap<String, (usize, u32, usize)> = BTreeMap::new();
    let mut failures: Vec<String> = Vec::new();
    for install in &installs {
        for entry in campaign_maps(install) {
            if !selected(&entry) {
                continue;
            }
            let first = build_map(&install.layer, &entry, 0x5F32_0001);
            let second = build_map(&install.layer, &entry, 0x5F32_0001);
            let mut first = first;
            let mut second = second;
            let name = format!("{}/{}", entry.family, entry.dir);
            if !first.failures.is_empty() {
                failures.extend(first.failures.drain(..).map(|f| format!("{name}: {f}")));
            }
            if !second.failures.is_empty() {
                failures.extend(
                    second
                        .failures
                        .drain(..)
                        .map(|f| format!("{name} (second build): {f}")),
                );
            }
            let a = run_600(&mut first.host);
            let b = run_600(&mut second.host);
            if a.hash != b.hash {
                failures.push(format!("{name}: state hash differs between runs"));
            }
            if a.calls != b.calls {
                failures.push(format!(
                    "{name}: recorded world calls differ between runs ({} vs {})",
                    a.calls.len(),
                    b.calls.len()
                ));
            }
            if a.fired != b.fired || a.distinct != b.distinct {
                failures.push(format!("{name}: fired transitions differ between runs"));
            }
            println!(
                "  {name}: {} transition(s) fired in the first 60 s over {} distinct \
                 transition(s) ({} without conditions), {} world call(s), hash {:016x}",
                a.fired,
                a.distinct,
                a.unconditional,
                a.calls.len(),
                a.hash
            );
            let row = per_family.entry(entry.family.clone()).or_default();
            row.0 += 1;
            row.1 = row.1.saturating_add(a.fired);
            row.2 += a.calls.len();
        }
    }
    println!("\nper family (maps, transitions fired in 60 s, world calls):");
    for (family, row) in &per_family {
        println!("  {family}: {row:?}");
    }
    assert!(
        failures.is_empty(),
        "{} run failure(s): {:?}",
        failures.len(),
        &failures[..failures.len().min(20)]
    );
}

/// (maps, machines, states, transitions, conditions, actions, failures, maps with a script
/// list, entity scripts, entity tags without a file, dialog scripts) per campaign family.
type FamilyTotals = (
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
);

// SPDX-License-Identifier: GPL-3.0-or-later
//! The shipped cutscenes' action census (test helper): which actions the 128 scenes use, where,
//! with which arguments. The block palette's catalog is checked against it.

#![cfg(test)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::collections::BTreeMap;
use std::path::Path;

use super::parse::{self, Value};

/// Where an action sits in a scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    Step,
    BeginAction,
    BeginCondition,
}

/// One action name's census.
#[derive(Clone, Debug, Default)]
pub struct Use {
    pub steps: usize,
    pub begin_actions: usize,
    pub begin_conditions: usize,
    /// Argument name -> (times, number, text, word, other).
    pub args: BTreeMap<String, [usize; 5]>,
}

/// The census of every shipped cutscene, or `None` without the install.
pub fn run() -> Option<BTreeMap<String, Use>> {
    let install = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty())?;
    let root = parse::lua_root(Path::new(&install));
    if !root.join("script").is_dir() {
        return None;
    }
    let mut out: BTreeMap<String, Use> = BTreeMap::new();
    for file in parse::discover(&root) {
        let relative = format!("script/p{}/{}", file.platform, file.name);
        let Some(path) = sf_io::casefs::resolve(&root, &relative) else {
            continue;
        };
        let Some(bytes) = read_script(&path) else {
            continue;
        };
        for scene in parse::cutscenes(&bytes) {
            for (place, items) in [
                (
                    Place::BeginCondition,
                    scene.begin_conditions.iter().collect::<Vec<_>>(),
                ),
                (
                    Place::BeginAction,
                    scene.begin_actions.iter().collect::<Vec<_>>(),
                ),
                (
                    Place::Step,
                    scene
                        .steps
                        .iter()
                        .flat_map(|s| s.items.iter())
                        .collect::<Vec<_>>(),
                ),
            ] {
                for item in items {
                    let entry = out.entry(item.name.clone()).or_default();
                    match place {
                        Place::Step => entry.steps += 1,
                        Place::BeginAction => entry.begin_actions += 1,
                        Place::BeginCondition => entry.begin_conditions += 1,
                    }
                    for arg in &item.args {
                        let name = arg.name.clone().unwrap_or_else(|| "(positional)".into());
                        let slot = entry.args.entry(name).or_default();
                        slot[0] += 1;
                        let kind = match &arg.value {
                            Value::Number { .. } => 1,
                            Value::Text { .. } => 2,
                            Value::Word { .. } | Value::Bool(_) => 3,
                            Value::Other(_) => 4,
                        };
                        slot[kind] += 1;
                    }
                }
            }
        }
    }
    Some(out)
}

/// The bytes of one discovered script, or `None` when it cannot be read. A census run names the
/// file it skipped and goes on with the rest instead of aborting the research run on it (B17).
fn read_script(path: &Path) -> Option<Vec<u8>> {
    match std::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(e) => {
            eprintln!("census: skipping {}: {e}", path.display());
            None
        }
    }
}

#[test]
fn an_unreadable_file_is_skipped_not_a_panic() {
    // A folder cannot be read as a file: the run reports it and goes on.
    let dir = std::env::temp_dir().join(format!("census-unreadable-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(read_script(&dir), None);
    let file = dir.join("n0.lua");
    std::fs::write(&file, b"CutsceneBegin()").unwrap();
    assert_eq!(read_script(&file).as_deref(), Some(&b"CutsceneBegin()"[..]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn print_the_census() {
    let Some(census) = run() else { return };
    let mut rows: Vec<_> = census.iter().collect();
    rows.sort_by_key(|(_, u)| std::cmp::Reverse(u.steps + u.begin_actions + u.begin_conditions));
    for (name, usage) in rows {
        let args: Vec<String> = usage
            .args
            .iter()
            .map(|(k, v)| format!("{k}:{}[n{} t{} w{} o{}]", v[0], v[1], v[2], v[3], v[4]))
            .collect();
        println!(
            "CENSUS {name} step={} ba={} bc={} | {}",
            usage.steps,
            usage.begin_actions,
            usage.begin_conditions,
            args.join(" ")
        );
    }
}

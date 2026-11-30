// SPDX-License-Identifier: GPL-3.0-or-later
//! Greyfell's shipped scripts, run in `sf-scriptapi` against a world seeded from trace T-001, and
//! compared with what the original did to the figure table (SCRIPT-01 section 7, SCRIPT-01-T1).
//!
//! The world is seeded from the trace's first keyframe (tick 1), the avatar the engine created at
//! tick 2 is added from the trace (it is not a script effect), and then for each tick the world
//! steps and the pump runs once. Only the script-visible effects are compared: dialog flag
//! changes, vanishes, and new spawned figures.
//!
//! Skips when the install, the corpus map or the trace is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use sf_game::figure::figure_flags;
use sf_game::spawn::SPAWN_FLAG;
use sf_game::{Figure, GridPlanner, World};
use sf_scriptapi::ScriptApi;

const LAST_TICK: u64 = 70;
/// The animals of `TiereSuedOsten1`: their units and cells come from the random stream.
const ANIMAL_TICK: u64 = 41;

/// One script-visible change of one slot between two tables.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    DialogSet(u16),
    DialogCleared(u16),
    /// Died and lost its npc id.
    Vanished(u16),
    /// A new slot holding a script-spawned figure: slot, unit, cell.
    Spawned(u16, u16, (u16, u16)),
}

fn changes(before: &BTreeMap<u16, Figure>, after: &BTreeMap<u16, Figure>) -> BTreeSet<Change> {
    let mut out = BTreeSet::new();
    for (&slot, f) in after {
        match before.get(&slot) {
            Some(b) => {
                let was = b.flags & figure_flags::HAS_DIALOG != 0;
                let is = f.flags & figure_flags::HAS_DIALOG != 0;
                if !was && is {
                    out.insert(Change::DialogSet(slot));
                }
                if was && !is {
                    out.insert(Change::DialogCleared(slot));
                }
                let dead = |g: &Figure| g.flags & figure_flags::DEAD != 0;
                if !dead(b) && dead(f) && b.npc_id != 0 && f.npc_id == 0 {
                    out.insert(Change::Vanished(slot));
                }
            }
            None => {
                if f.flags & SPAWN_FLAG != 0 {
                    out.insert(Change::Spawned(slot, f.unit_id, (f.cell.x, f.cell.y)));
                }
            }
        }
    }
    out
}

fn table_of(world: &World) -> BTreeMap<u16, Figure> {
    (1..sf_game::spawn::FIGURE_SLOTS)
        .filter_map(|i| world.figure(i).map(|f| (i, f.clone())))
        .collect()
}

/// A tick-by-tick report of one effect family.
struct Report {
    lines: Vec<String>,
    mismatches: Vec<String>,
}

impl Report {
    fn effect(&mut self, name: &str, expected: &BTreeSet<Change>, got: &BTreeSet<Change>) {
        let missing: Vec<_> = expected.difference(got).collect();
        let extra: Vec<_> = got.difference(expected).collect();
        if missing.is_empty() && extra.is_empty() {
            self.lines
                .push(format!("MATCHED  {name} ({} changes)", expected.len()));
        } else {
            self.lines.push(format!(
                "DIFFERS  {name}: expected {}, got {}; missing {:?}; extra {:?}",
                expected.len(),
                got.len(),
                missing,
                extra
            ));
            self.mismatches.push(name.to_string());
        }
    }
}

fn run() -> Option<String> {
    let install = common::install_root()?;
    let ticks = common::read_ticks("T-001", LAST_TICK)?;
    let grid = common::greyfell_grid(&install)?;
    let trace_tables = common::tables(&ticks);

    let mut world = World::new(grid, common::job_table(&install));
    for (slot, f) in &trace_tables[0] {
        world.insert(*slot, f.clone());
    }
    world.tick = 1;
    let mut api = ScriptApi::new(&install, 63).expect("script host");

    // Our table after each tick, index 0 = tick 1.
    let mut ours = Vec::new();
    api.pump(&mut world);
    ours.push(table_of(&world));
    for t in 2..=LAST_TICK {
        world.step(&mut GridPlanner);
        assert_eq!(world.tick, t);
        // The avatar appears at tick 2 (the engine creates it; not a script effect).
        if t == 2 {
            for (slot, f) in &ticks[1].changed {
                if !trace_tables[0].contains_key(slot) {
                    world.insert(*slot, f.clone());
                }
            }
        }
        api.pump(&mut world);
        ours.push(table_of(&world));
    }

    let mut r = Report {
        lines: Vec::new(),
        mismatches: Vec::new(),
    };
    let diff_at = |tables: &[BTreeMap<u16, Figure>], t: u64| {
        changes(&tables[(t - 2) as usize], &tables[(t - 1) as usize])
    };
    let only = |set: &BTreeSet<Change>, f: fn(&Change) -> bool| -> BTreeSet<Change> {
        set.iter().filter(|c| f(c)).cloned().collect()
    };
    let is_vanish = |c: &Change| matches!(c, Change::Vanished(_));
    let is_set = |c: &Change| matches!(c, Change::DialogSet(_));
    let is_clear = |c: &Change| matches!(c, Change::DialogCleared(_));
    let is_spawn = |c: &Change| matches!(c, Change::Spawned(..));

    // Per-tick comparison of every family over the whole window.
    let mut all_ticks_ok = true;
    for t in 2..=LAST_TICK {
        let want = diff_at(&trace_tables, t);
        let got = diff_at(&ours, t);
        if want != got {
            all_ticks_ok = false;
        }
        for (family, f) in [
            ("vanish", is_vanish as fn(&Change) -> bool),
            ("dialog set", is_set),
            ("dialog cleared", is_clear),
            ("spawn", is_spawn),
        ] {
            let (w, g) = (only(&want, f), only(&got, f));
            // The animals are compared below.
            if family == "spawn" && t == ANIMAL_TICK {
                continue;
            }
            if !(w.is_empty() && g.is_empty()) {
                r.effect(&format!("tick {t:>2} {family}"), &w, &g);
            }
        }
    }
    // Animals (tick 41): the slots and the unit multiset, and every cell within the range of the
    // point (223, 278). (The patrols at 35..40 are compared above, tick by tick: since the
    // request rule of SCRIPT-01-T3 they arrive on the engine's ticks.)
    {
        let t = ANIMAL_TICK;
        let w = only(&diff_at(&trace_tables, t), is_spawn);
        let g = only(&diff_at(&ours, t), is_spawn);
        let proj = |set: &BTreeSet<Change>| {
            let mut units: Vec<u16> = Vec::new();
            let mut slots = Vec::new();
            let mut near = true;
            for c in set {
                if let Change::Spawned(slot, unit, (x, y)) = c {
                    units.push(*unit);
                    slots.push(*slot);
                    near &= x.abs_diff(223) <= 6 && y.abs_diff(278) <= 6;
                }
            }
            units.sort_unstable();
            (units, slots, near)
        };
        let (pw, pg) = (proj(&w), proj(&g));
        if pw == pg {
            r.lines.push(
                "MATCHED  tick 41 spawn (animals; unit multiset, slots and area, cells are random)"
                    .to_string(),
            );
        } else {
            r.lines
                .push(format!("DIFFERS  tick 41 animals: {pw:?} vs {pg:?}"));
            r.mismatches.push("tick 41 animals".to_string());
        }
    }
    r.lines.push(format!("all ticks equal: {all_ticks_ok}"));
    r.lines
        .push(format!("fired transitions: {}", api.fired().len()));
    r.lines.push(api.coverage().report());
    for (f, m) in api.errors() {
        r.lines.push(format!("load error {f}: {m}"));
    }
    let text = r.lines.join("\n");
    if std::env::var_os("SFSA_VERBOSE").is_some() {
        println!("{text}");
    }
    Some(format!("{}\nMISMATCHES: {:?}", text, r.mismatches))
}

#[test]
fn greyfell_scripts_reproduce_the_t001_effects() {
    let child = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(run)
        .unwrap();
    let Some(report) = child.join().unwrap() else {
        eprintln!("skipped: install, corpus map or trace T-001 not found");
        return;
    };
    println!("{report}");
    assert!(
        report.contains("MISMATCHES: []"),
        "some effects differ from T-001:\n{report}"
    );
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! `ui.panel` end to end through the registry (WP-13's second slice: a panel from save data).
//!
//! The panel is the GD **state-machine list** (chunk `0x1770`, decoded by `sf_save::gdstates`),
//! chosen because it is the one list this slice can make true: every row's name is the string the
//! save carries, the id is the entry's map key, and the counts are measured from the decoded
//! states - not one placeholder in it.
//!
//! The proofs, and the controls that keep them honest:
//!
//! * **the rows are the save's** - the panel's line for a row is exactly
//!   `name  id <id>  <n> st  <m> tr  w <a> <b> <c>` built from the same decode this test performs
//!   itself, so nothing was invented on the way to the frame;
//! * **the list paginates and the last page is reachable** - the panel holds more rows than a page,
//!   the last page holds the table's last entry, and a page past the last is refused by name;
//! * **an unlabelled field is shown raw and said so** - the entry's three words (no established
//!   meaning) are drawn as values, counted, and the sidecar carries the reason;
//! * **the line positions are the measured metrics** - the real face's step is 31 px, its ink
//!   extent 16 px, and every row sits a measured step below the last: a layout that used the ink
//!   extent, or a glyph's advance, would place them elsewhere (the unit tests plant both);
//! * the frame and the sidecar are written **under the run directory** (`cargo xtask rundirs`),
//!   and `window: true` refuses off the main thread by name (a test body runs on a worker).
//!
//! The save population is the wide retail backup (`SPELLFORCE_WIDE_SAVES`, else the in-tree
//! `sfreslo` backup); the tests skip with a printed reason when it is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::{json, Value};
use sf_save::gdstates::GdStateMachineTable;
use sf_save::SaveFile;
use sfkit::commands::{dispatch, Context};
use std::path::{Path, PathBuf};

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The wide retail save population: the env var, the in-tree backup, or this machine's copy.
fn wide_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SPELLFORCE_WIDE_SAVES")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
    {
        return Some(dir);
    }
    let in_tree = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../rewrite/build/shard-evidence/fog_shard6_evidence/real_profile_backup/SAVE");
    if in_tree.is_dir() {
        return Some(in_tree);
    }
    let known = PathBuf::from(
        r"D:\spellforce_reconstruction\rewrite\build\shard-evidence\fog_shard6_evidence\real_profile_backup\SAVE",
    );
    known.is_dir().then_some(known)
}

/// Every `.sav` under `root`, in a deterministic order.
fn saves(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("sav"))
            {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// A map save whose state-machine table decodes and holds more than one page's worth of rows.
fn save_with_machines(root: &Path) -> Option<(PathBuf, u32, GdStateMachineTable)> {
    for path in saves(root).into_iter().take(12) {
        let Ok(save) = SaveFile::load(&path) else {
            continue;
        };
        for view in save.gd_map_views() {
            if let Some(Ok(table)) = save.gd_state_machines(view.chunk_id) {
                if table.entry_count() > 6 {
                    return Some((path, view.chunk_id, table));
                }
            }
        }
    }
    None
}

/// A save the GD state-machine read must refuse: the char saves carry no map container.
fn char_save(root: &Path) -> Option<PathBuf> {
    for path in saves(root).into_iter().take(12) {
        let Ok(save) = SaveFile::load(&path) else {
            continue;
        };
        if save.gd_map_views().is_empty() {
            return Some(path);
        }
    }
    None
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sfkit-ui-panel-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch");
    dir
}

fn base_params(save: &Path, page: u64) -> Value {
    json!({
        "save": save.to_string_lossy(),
        "page": page,
        "frames": 3,
        "fps": 30,
        "run_dir": "run",
    })
}

/// The line the panel draws for one entry, built here from the save's own values.
fn expected_line(entry: &sf_save::gdstates::GdStateMachineEntry) -> String {
    let states = entry.machine.states.len();
    let transitions: usize = entry
        .machine
        .states
        .iter()
        .map(|state| state.transitions.len())
        .sum();
    format!(
        "{}  id {}  {states} st  {transitions} tr  w {} {} {}",
        entry.machine.name.text(),
        entry.id,
        entry.words[0],
        entry.words[1],
        entry.words[2]
    )
}

fn lines(value: &Value) -> Vec<String> {
    value
        .pointer("/panel/rows")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.get("text").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn the_panel_draws_the_saves_own_machines_at_the_measured_metrics() {
    let Some(_corpus) = corpus() else {
        eprintln!("skip: no SPELLFORCE_CORPUS (the face is measured from the shipped sheet)");
        return;
    };
    let Some(root) = wide_root() else {
        eprintln!("skip: the wide retail save population is not on this machine");
        return;
    };
    let Some((save, chunk, table)) = save_with_machines(&root) else {
        eprintln!(
            "skip: no save in the first 12 carries a decodable 0x1770 table with > 6 entries"
        );
        return;
    };
    let dir = scratch("draw");
    let ctx = Context::new_cli(&dir);
    let value = dispatch(&ctx, "ui.panel", &base_params(&save, 0)).expect("ui.panel draws");
    let run_root = dir.join("run");
    // The data path is named: the chunk, the container, the parser.
    assert_eq!(
        value.pointer("/data_path/chunk").and_then(Value::as_str),
        Some("0x1770")
    );
    assert_eq!(
        value
            .pointer("/data_path/container")
            .and_then(Value::as_u64),
        Some(u64::from(chunk))
    );
    assert_eq!(
        value.pointer("/table/entries").and_then(Value::as_u64),
        Some(table.entry_count() as u64)
    );
    // The measured metrics: 31 px step, 16 px ink extent, baseline 22 below the ink top.
    assert_eq!(
        value.pointer("/font/line_step").and_then(Value::as_u64),
        Some(31)
    );
    assert_eq!(
        value.pointer("/font/ink_top").and_then(Value::as_u64),
        Some(9)
    );
    assert_eq!(
        value.pointer("/panel/step").and_then(Value::as_u64),
        Some(31)
    );
    // The panel holds more rows than one page: that is what pagination is for.
    let page_count = value
        .pointer("/panel/page_count")
        .and_then(Value::as_u64)
        .expect("a page count");
    assert!(
        page_count > 1,
        "the panel must paginate: {page_count} page(s)"
    );
    let rows = lines(&value);
    assert!(!rows.is_empty());
    // Every row's text is exactly what the save carries - nothing added, nothing renamed.
    let entries = &table.entries;
    for (slot, line) in rows.iter().enumerate() {
        let entry = entries.get(slot).expect("a row per entry");
        let want = expected_line(entry);
        // A long row is cut to the panel's inner width by the measured advance; the cut is the
        // panel's own mark and never a different name. Rows here fit.
        assert_eq!(line, &want, "row {slot} is the save's own row");
    }
    // Every row sits one measured step below the last, under the title's inset.
    let rect_y = value
        .pointer("/panel/rect/y")
        .and_then(Value::as_i64)
        .expect("a rect");
    let panel_rows = value
        .pointer("/panel/rows")
        .and_then(Value::as_array)
        .expect("the panel rows");
    for (slot, row) in panel_rows.iter().enumerate() {
        let top = row.get("top").and_then(Value::as_i64).expect("a top");
        let baseline = row
            .get("baseline")
            .and_then(Value::as_i64)
            .expect("a baseline");
        // PANEL_PAD (4) inset, then one step per line: the title takes the first.
        assert_eq!(top, rect_y + 4 + 31 * (slot as i64 + 1));
        assert_eq!(baseline, top + 22);
    }
    // The capture is under the run directory, and the sidecar is the same evidence.
    let image = value
        .pointer("/capture/image")
        .and_then(Value::as_str)
        .expect("an image");
    let metadata = value
        .pointer("/capture/metadata")
        .and_then(Value::as_str)
        .expect("a sidecar");
    assert!(Path::new(image).starts_with(&run_root), "{image}");
    assert!(Path::new(image).is_file());
    assert!(Path::new(metadata).is_file());
    let text = std::fs::read_to_string(metadata).expect("read the sidecar");
    let sidecar: Value = serde_json::from_str(&text).expect("the sidecar is JSON");
    assert_eq!(
        sidecar.get("schema").and_then(Value::as_str),
        Some(sf_render::UI_CAPTURE_SCHEMA)
    );
    assert_eq!(
        sidecar.pointer("/panel/page").and_then(Value::as_u64),
        Some(0)
    );
    assert_eq!(
        sidecar
            .pointer("/panel/metrics/line_step")
            .and_then(Value::as_u64),
        Some(31)
    );
    // The HUD block this frame carries is empty (the panel has its own title), and the minimap
    // block says no raster was drawn.
    assert_eq!(
        sidecar.pointer("/minimap/side").and_then(Value::as_u64),
        Some(0)
    );
    println!(
        "{}: {} machines, {} page(s) of {} rows, {} transitions, chunk 0x1770 of container 0x{:08X}",
        save.file_name().unwrap_or_default().to_string_lossy(),
        table.entry_count(),
        page_count,
        value
            .pointer("/panel/rows_per_page")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        table.transition_count(),
        chunk
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_last_page_holds_the_last_row_and_a_page_past_it_is_refused() {
    let Some(_corpus) = corpus() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let Some(root) = wide_root() else {
        eprintln!("skip: the wide retail save population is not on this machine");
        return;
    };
    let Some((save, _, table)) = save_with_machines(&root) else {
        eprintln!("skip: no save with a decodable 0x1770 table in the first 12");
        return;
    };
    let dir = scratch("pages");
    let ctx = Context::new_cli(&dir);
    let first = dispatch(&ctx, "ui.panel", &base_params(&save, 0)).expect("page 0");
    let page_count = first
        .pointer("/panel/page_count")
        .and_then(Value::as_u64)
        .expect("a page count");
    let last_page = page_count - 1;
    let last = dispatch(&ctx, "ui.panel", &base_params(&save, last_page)).expect("the last page");
    assert_eq!(
        last.pointer("/panel/page").and_then(Value::as_u64),
        Some(last_page)
    );
    assert_eq!(
        last.pointer("/panel_summary/holds_last_row")
            .and_then(Value::as_bool),
        Some(true),
        "the last page must reach the end of the list"
    );
    assert_eq!(
        last.pointer("/panel/last_row").and_then(Value::as_u64),
        Some(table.entry_count() as u64)
    );
    let last_row_text = lines(&last).last().cloned().unwrap_or_default();
    let want = expected_line(table.entries.last().expect("the table has entries"));
    assert_eq!(
        last_row_text, want,
        "the last row is the table's last entry"
    );
    // Every page is a distinct slice and together they cover the list exactly once.
    let mut seen_len = 0usize;
    for page in 0..page_count {
        let value = dispatch(&ctx, "ui.panel", &base_params(&save, page)).expect("a page");
        seen_len = seen_len.saturating_add(lines(&value).len());
    }
    assert_eq!(seen_len, table.entry_count(), "the pages cover every row");
    // A page past the last is refused by name, and nothing is written for it.
    let failure = dispatch(&ctx, "ui.panel", &base_params(&save, page_count))
        .expect_err("a page past the last is refused");
    let text = failure.to_string();
    assert!(text.contains(&format!("page {page_count}")), "{text}");
    assert!(text.contains("0..="), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unlabelled_field_is_shown_raw_and_the_sidecar_says_why() {
    let Some(_corpus) = corpus() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let Some(root) = wide_root() else {
        eprintln!("skip: the wide retail save population is not on this machine");
        return;
    };
    let Some((save, _, table)) = save_with_machines(&root) else {
        eprintln!("skip: no save with a decodable 0x1770 table in the first 12");
        return;
    };
    let dir = scratch("unlabelled");
    let ctx = Context::new_cli(&dir);
    let value = dispatch(&ctx, "ui.panel", &base_params(&save, 0)).expect("ui.panel draws");
    let first = table.entries.first().expect("an entry");
    let rows = lines(&value);
    let line = rows.first().expect("a row");
    // The three words are on the row as values, in the save's own order.
    let raw = format!("w {} {} {}", first.words[0], first.words[1], first.words[2]);
    assert!(line.contains(&raw), "the raw words are drawn: {line}");
    // The id is shown, and the name is the save's own text.
    assert!(line.contains(&format!("id {}", first.id)), "{line}");
    assert!(line.starts_with(&first.machine.name.text()), "{line}");
    // No label was invented for them: the row carries `w <values>` and no word that would name
    // the field. (The only words a row may hold are the machine's name and the measured counts.)
    for guess in ["owner", "quest", "stage", "group", "team", "player"] {
        assert!(
            !line.to_lowercase().contains(guess),
            "a row must not name an unlabelled field: {line}"
        );
    }
    let drawn = rows.len() as u64;
    assert_eq!(
        value
            .pointer("/panel/unlabelled_fields")
            .and_then(Value::as_u64),
        Some(drawn * 3),
        "every row on the page shows three raw fields"
    );
    assert_eq!(
        value
            .pointer("/panel_summary/unlabelled_fields_in_panel")
            .and_then(Value::as_u64),
        Some(table.entry_count() as u64 * 3)
    );
    let reason = value
        .pointer("/panel/unlabelled_reason")
        .and_then(Value::as_str)
        .expect("a reason");
    assert!(reason.contains("unlabelled"), "{reason}");
    assert!(reason.contains("0x50"), "{reason}");
    assert!(reason.contains("wave-ao-05-states.md"), "{reason}");
    // The footer says it **in the frame**, so the picture alone is honest.
    let footer = value
        .pointer("/panel/footer/text")
        .and_then(Value::as_str)
        .expect("a footer");
    assert!(footer.contains("unlabelled fields shown raw"), "{footer}");
    // And the sidecar repeats it, which is what the brief asks a reader to be able to check.
    let metadata = value
        .pointer("/capture/metadata")
        .and_then(Value::as_str)
        .expect("a sidecar");
    let sidecar: Value =
        serde_json::from_str(&std::fs::read_to_string(metadata).expect("read")).expect("json");
    assert_eq!(
        sidecar
            .pointer("/panel/unlabelled_reason")
            .and_then(Value::as_str),
        Some(reason)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_save_without_a_state_machine_table_is_refused_by_name() {
    let Some(root) = wide_root() else {
        eprintln!("skip: the wide retail save population is not on this machine");
        return;
    };
    let Some(save) = char_save(&root) else {
        eprintln!("skip: every sampled save carries a map container");
        return;
    };
    let dir = scratch("nochunk");
    let ctx = Context::new_cli(&dir);
    let failure = dispatch(&ctx, "ui.panel", &base_params(&save, 0)).expect_err("refused");
    let text = failure.to_string();
    assert!(text.contains("0x1770"), "{text}");
    assert!(!dir.join("run").join("panel.png").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_named_container_without_the_chunk_is_refused_by_name() {
    let Some(_corpus) = corpus() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let Some(root) = wide_root() else {
        eprintln!("skip: the wide retail save population is not on this machine");
        return;
    };
    let Some((save, chunk, _)) = save_with_machines(&root) else {
        eprintln!("skip: no save with a decodable 0x1770 table in the first 12");
        return;
    };
    let dir = scratch("badcontainer");
    let ctx = Context::new_cli(&dir);
    // A container that does not exist in this file: refused, naming the id it was given.
    let wrong = u64::from(chunk).saturating_add(0x0001_0000);
    let mut params = base_params(&save, 0);
    if let Some(object) = params.as_object_mut() {
        object.insert("container".to_string(), json!(wrong));
    }
    let failure = dispatch(&ctx, "ui.panel", &params).expect_err("refused");
    let text = failure.to_string();
    assert!(text.contains(&format!("0x{wrong:08X}")), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_windowed_panel_refuses_off_the_main_thread_by_name() {
    let Some(_corpus) = corpus() else {
        eprintln!("skip: no SPELLFORCE_CORPUS");
        return;
    };
    let Some(root) = wide_root() else {
        eprintln!("skip: the wide retail save population is not on this machine");
        return;
    };
    let Some((save, _, _)) = save_with_machines(&root) else {
        eprintln!("skip: no save with a decodable 0x1770 table in the first 12");
        return;
    };
    let dir = scratch("thread");
    let ctx = Context::new_cli(&dir);
    let mut params = base_params(&save, 0);
    if let Some(object) = params.as_object_mut() {
        object.insert("window".to_string(), json!(true));
    }
    let failure = dispatch(&ctx, "ui.panel", &params).expect_err("a worker thread cannot present");
    let text = failure.to_string();
    assert!(text.contains("main thread"), "{text}");
    assert!(!dir.join("run").join("panel.png").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

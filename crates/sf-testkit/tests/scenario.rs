// SPDX-License-Identifier: GPL-3.0-or-later
//! Scenario replay, event log and report tests.
//!
//! The determinism contract (`AGENTS.md`, rule "Determinism") is asserted here: same scenario ⇒ same
//! hash; changed input ⇒ moved hash; a run writes an event log whose lines are caused by the
//! runner.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde_json::Value;
use sf_testkit::eventlog::EventLog;
use sf_testkit::scenario::{
    read_bounded, run, run_file, Scenario, ScenarioFile, Step, MAX_MAP_ID_BYTES,
    MAX_SCENARIO_ASSERTIONS, MAX_SCENARIO_BYTES, MAX_SCENARIO_TICKS, SCHEMA_V1,
};
use std::path::Path;

fn fixture_path(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

#[test]
fn same_scenario_replays_to_the_same_hash() {
    let scenario: Scenario =
        serde_json::from_str(&std::fs::read_to_string(fixture_path("noop.scenario.json")).unwrap())
            .unwrap();
    let a = run(&scenario).unwrap();
    let b = run(&scenario).unwrap();
    assert_eq!(a.replay_hash, b.replay_hash);
    assert_eq!(a.steps, 2);
}

#[test]
fn changed_input_moves_the_hash() {
    let base = Scenario {
        name: "probe".into(),
        seed: 1,
        steps: vec![Step {
            id: "noop".into(),
            params: Value::Null,
        }],
    };
    let mut changed = base.clone();
    changed.seed = 2;
    assert_ne!(
        run(&base).unwrap().replay_hash,
        run(&changed).unwrap().replay_hash
    );
    let mut order = base.clone();
    order.steps.push(Step {
        id: "noop".into(),
        params: Value::Null,
    });
    assert_ne!(
        run(&base).unwrap().replay_hash,
        run(&order).unwrap().replay_hash
    );
}

#[test]
fn run_file_matches_direct_run_and_report_json_is_shaped() {
    let report = run_file(&fixture_path("noop.scenario.json")).unwrap();
    let direct = run(&Scenario {
        name: "noop".into(),
        seed: 1,
        steps: vec![
            Step {
                id: "noop".into(),
                params: Value::Object(Default::default()),
            },
            Step {
                id: "noop".into(),
                params: Value::Object(Default::default()),
            },
        ],
    })
    .unwrap();
    assert_eq!(report.replay_hash, direct.replay_hash);
    let json = report.to_json();
    assert_eq!(json.get("scenario").and_then(|v| v.as_str()), Some("noop"));
    assert!(json
        .get("replay_hash")
        .and_then(|v| v.as_str())
        .is_some_and(|s| s.len() == 16));
}

#[test]
fn event_log_lines_are_caused_and_counted() {
    let dir = std::env::temp_dir().join(format!("sf-testkit-evt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("events.jsonl");
    let mut log = EventLog::create(&path).unwrap();
    let empty = Value::Object(serde_json::Map::new());
    log.emit(
        "sim:start",
        0,
        &serde_json::json!({"scenario":"t","seed":1}),
    )
    .unwrap();
    log.emit("sim:step", 1, &empty).unwrap();
    log.emit("sim:end", 2, &serde_json::json!({"steps":2}))
        .unwrap();
    log.flush().unwrap();
    assert_eq!(log.lines(), 3);
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].contains("sim:start"));
    assert!(lines[2].contains("sim:end"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn manifest_counts_and_hash_are_input_sensitive() {
    let dir = std::env::temp_dir().join(format!("sf-testkit-man-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("a")).unwrap();
    std::fs::write(dir.join("a").join("x.txt"), b"hi").unwrap();
    let m = sf_testkit::manifest::walk(&dir, "corpus");
    assert!(m.location.present);
    assert_eq!(m.total_files, 1);
    assert_eq!(m.total_bytes, 2);
    // Absent root reports absent instead of panicking.
    let absent = sf_testkit::manifest::walk(&dir.join("nope"), "corpus");
    assert!(!absent.location.present);
    assert_eq!(absent.total_files, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- the v1 scenario format (T17.8) --------------------------------------------------------

/// A minimal valid v1 file. Each test mutates it into exactly one malformed shape, so a
/// refusal is attributable to that mutation and not to something else.
fn valid_v1() -> String {
    r#"{
      "schema": "openforce.scenario.v1",
      "id": "t",
      "seed": 1,
      "map": "m",
      "ticks": 4,
      "input": [
        { "tick": 0, "command": { "kind": "spawn", "entity": 1, "owner": 1, "at": { "x": 0, "y": 0 } } }
      ],
      "assert": { "final_tick": 4, "entities": 1 }
    }"#
    .to_string()
}

#[test]
fn a_v1_scenario_parses_and_carries_its_fields() {
    let scenario = ScenarioFile::parse(&valid_v1()).unwrap();
    assert_eq!(scenario.schema, SCHEMA_V1);
    assert_eq!(scenario.id, "t");
    assert_eq!(scenario.seed, 1);
    assert_eq!(scenario.map, "m");
    assert_eq!(scenario.ticks, 4);
    assert_eq!(scenario.input.len(), 1);
    assert_eq!(scenario.assert.final_tick, Some(4));
    assert_eq!(scenario.assert.entities, Some(1));
    // A file with no `script` block is a plain command log, exactly as before the block existed.
    assert!(scenario.script.is_none());
}

/// The `script` block (WP-10f): a program and the figure table it needs. It parses, it carries
/// its rows, and it is *optional* - every earlier scenario file stays valid.
#[test]
fn a_v1_scenario_carries_a_script_block() {
    let text = valid_v1().replace(
        "\"ticks\": 4,",
        "\"script\": { \"source\": \"CGdsFigureGoto:new(7, 1, 2, 0, 0, 0)\", \
         \"bind\": [{ \"npc\": 7, \"entity\": 1 }] }, \"ticks\": 4,",
    );
    let scenario = ScenarioFile::parse(&text).unwrap();
    let script = scenario.script.expect("a script block");
    assert!(script.source.contains("CGdsFigureGoto"));
    assert_eq!(script.bind.len(), 1);
    assert_eq!(script.bind[0].npc, 7);
    assert_eq!(script.bind[0].entity, 1);
}

#[test]
fn an_empty_or_oversized_script_program_is_refused() {
    let empty = valid_v1().replace(
        "\"ticks\": 4,",
        "\"script\": { \"source\": \"   \" }, \"ticks\": 4,",
    );
    let err = ScenarioFile::parse(&empty).unwrap_err().to_string();
    assert!(err.contains("script.source"), "{err}");

    let oversize = valid_v1().replace(
        "\"ticks\": 4,",
        &format!(
            "\"script\": {{ \"source\": \"{}\" }}, \"ticks\": 4,",
            "x".repeat(sf_testkit::scenario::MAX_SCRIPT_BYTES + 1)
        ),
    );
    let err = ScenarioFile::parse(&oversize).unwrap_err().to_string();
    assert!(err.contains("script.source"), "{err}");
    assert!(err.contains("maximum"), "{err}");
}

/// A typo inside the block is refused too, like every other field (`deny_unknown_fields`).
#[test]
fn an_unknown_script_field_is_refused() {
    let text = valid_v1().replace(
        "\"ticks\": 4,",
        "\"script\": { \"source\": \"x = 1\", \"binding\": [] }, \"ticks\": 4,",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("binding"), "{err}");
}

/// A stray field is a typo, and a typo must be refused rather than ignored — the same rule the
/// registry enforces on command params (`commands::validate_params`).
#[test]
fn an_unknown_field_is_refused_naming_it() {
    let text = valid_v1().replace("\"ticks\": 4,", "\"ticks\": 4, \"tick\": 4,");
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("tick"), "{err}");
    assert!(err.contains("unknown field"), "{err}");
}

#[test]
fn a_missing_required_field_is_refused_naming_it() {
    let text = valid_v1().replace("\"ticks\": 4,", "");
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("ticks"), "{err}");
}

/// Every refusal names the field it is about, so a suite of files is diagnosable.
#[test]
fn an_input_tick_past_the_run_length_is_refused_naming_the_field() {
    // The input entry lands on tick 4 but the run is only 4 ticks long (0..4).
    let text = valid_v1().replace("\"tick\": 0,", "\"tick\": 4,");
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("input[0].tick"), "{err}");
    assert!(err.contains("4 ticks long"), "{err}");
}

#[test]
fn input_entries_out_of_order_are_refused_naming_the_field() {
    let text = r#"{
      "schema": "openforce.scenario.v1",
      "seed": 1,
      "map": "m",
      "ticks": 4,
      "input": [
        { "tick": 2, "command": { "kind": "spawn", "entity": 1, "owner": 1, "at": { "x": 0, "y": 0 } } },
        { "tick": 1, "command": { "kind": "spawn", "entity": 2, "owner": 1, "at": { "x": 0, "y": 0 } } }
      ],
      "assert": { "final_tick": 4 }
    }"#;
    let err = ScenarioFile::parse(text).unwrap_err().to_string();
    assert!(err.contains("input[1].tick"), "{err}");
    assert!(err.contains("non-decreasing"), "{err}");
}

#[test]
fn an_input_command_that_is_not_an_object_is_refused_naming_the_field() {
    let text = valid_v1().replace(
        "{ \"kind\": \"spawn\", \"entity\": 1, \"owner\": 1, \"at\": { \"x\": 0, \"y\": 0 } }",
        "\"spawn\"",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("input[0].command"), "{err}");
}

/// A check that cannot fail is not a check (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8): an `assert` that asserts
/// nothing is refused.
#[test]
fn an_empty_assert_is_refused() {
    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": {}",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("'assert'"), "{err}");
    assert!(err.contains("asserts nothing"), "{err}");
}

/// An assertion about what an owner holds, or has built, is an assertion: the two economy blocks
/// count as asserting something, so a file that carries only them is not refused as empty.
#[test]
fn an_economy_assertion_alone_is_not_an_empty_assert() {
    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"resources\": [ { \"owner\": 1, \"resource\": \"wood\", \"amount\": 25 } ] }",
    );
    let scenario = ScenarioFile::parse(&text).unwrap();
    assert!(!scenario.assert.is_empty());
    assert_eq!(scenario.assert.resources.len(), 1);

    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"buildings\": [ { \"owner\": 1, \"building\": 7, \"count\": 1 } ] }",
    );
    let scenario = ScenarioFile::parse(&text).unwrap();
    assert!(!scenario.assert.is_empty());
    assert_eq!(scenario.assert.buildings.len(), 1);
    assert_eq!(scenario.assert.buildings[0].building, 7);
    assert_eq!(scenario.assert.buildings[0].count, 1);
    assert_eq!(
        scenario.assert.buildings[0].ready, None,
        "omitted asserts nothing"
    );
}

/// A building expectation that cannot be true is refused, naming the field.
#[test]
fn a_buildings_expectation_that_cannot_hold_is_refused() {
    let with = |block: &str| {
        valid_v1().replace(
            "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
            &format!("\"assert\": {{ \"buildings\": [ {{ {block} }} ] }}"),
        )
    };
    let err = ScenarioFile::parse(&with("\"owner\": 1, \"building\": 0, \"count\": 1"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("assert.buildings[0].building"), "{err}");
    assert!(err.contains("is 0"), "{err}");

    let err = ScenarioFile::parse(&with("\"owner\": 1, \"building\": 7, \"count\": -1"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("assert.buildings[0].count"), "{err}");

    let err = ScenarioFile::parse(&with(
        "\"owner\": 1, \"building\": 7, \"count\": 1, \"ready\": 2",
    ))
    .unwrap_err()
    .to_string();
    assert!(err.contains("assert.buildings[0].ready"), "{err}");
    assert!(err.contains("between 0 and the count"), "{err}");

    let err = ScenarioFile::parse(&with(
        "\"owner\": 1, \"building\": 7, \"count\": 1, \"ready\": -1",
    ))
    .unwrap_err()
    .to_string();
    assert!(err.contains("assert.buildings[0].ready"), "{err}");

    // A pair may be expected once, and a misspelled field is refused rather than ignored.
    let err = ScenarioFile::parse(&with(
        "\"owner\": 1, \"building\": 7, \"count\": 1, \"ready\": 1, \"id\": 2",
    ))
    .unwrap_err()
    .to_string();
    assert!(err.contains("unknown field"), "{err}");
}

/// The `level` and `cells` fields a scenario uses to assert a research and a footprint: they parse,
/// carry their values, and each way they cannot hold is refused naming the field.
#[test]
fn a_footprint_and_level_expectation_parses_and_is_validated() {
    let with = |block: &str| {
        valid_v1().replace(
            "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
            &format!("\"assert\": {{ \"buildings\": [ {{ {block} }} ] }}"),
        )
    };
    let scenario = ScenarioFile::parse(&with(
        "\"owner\": 1, \"building\": 7, \"count\": 1, \"level\": 1, \"cells\": [ [4, 4], [5, 4] ]",
    ))
    .expect("a footprint and level expectation parses");
    let expectation = &scenario.assert.buildings[0];
    assert_eq!(expectation.level, Some(1));
    assert_eq!(expectation.cells, Some(vec![[4, 4], [5, 4]]));

    // A negative level.
    let err = ScenarioFile::parse(&with(
        "\"owner\": 1, \"building\": 7, \"count\": 1, \"level\": -1",
    ))
    .unwrap_err()
    .to_string();
    assert!(err.contains("assert.buildings[0].level"), "{err}");
    assert!(err.contains("cannot be negative"), "{err}");

    // `cells` needs a single building to belong to.
    let err = ScenarioFile::parse(&with(
        "\"owner\": 1, \"building\": 7, \"count\": 2, \"cells\": [ [4, 4] ]",
    ))
    .unwrap_err()
    .to_string();
    assert!(err.contains("assert.buildings[0].cells"), "{err}");
    assert!(err.contains("count of 1"), "{err}");

    // An empty footprint, and a repeated cell.
    let err = ScenarioFile::parse(&with(
        "\"owner\": 1, \"building\": 7, \"count\": 1, \"cells\": []",
    ))
    .unwrap_err()
    .to_string();
    assert!(err.contains("assert.buildings[0].cells"), "{err}");
    assert!(err.contains("is empty"), "{err}");
    let err = ScenarioFile::parse(&with(
        "\"owner\": 1, \"building\": 7, \"count\": 1, \"cells\": [ [4, 4], [4, 4] ]",
    ))
    .unwrap_err()
    .to_string();
    assert!(err.contains("assert.buildings[0].cells"), "{err}");
    assert!(err.contains("repeats (4, 4)"), "{err}");

    // A misspelled new field is refused rather than ignored.
    let err = ScenarioFile::parse(&with(
        "\"owner\": 1, \"building\": 7, \"count\": 1, \"footprint\": [ [4, 4] ]",
    ))
    .unwrap_err()
    .to_string();
    assert!(err.contains("unknown field"), "{err}");
}

#[test]
fn a_duplicate_building_expectation_is_refused_naming_the_field() {
    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"buildings\": [ \
           { \"owner\": 1, \"building\": 7, \"count\": 1 }, \
           { \"owner\": 1, \"building\": 7, \"count\": 2 } ] }",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("assert.buildings[1]"), "{err}");
    assert!(err.contains("repeats owner 1 building 7"), "{err}");
}

#[test]
fn a_state_hash_that_is_not_canonical_hex_is_refused_naming_the_field() {
    let text = valid_v1().replace(
        "\"final_tick\": 4, \"entities\": 1",
        "\"state_hash\": \"NOTAHEX\"",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("assert.state_hash"), "{err}");
}

#[test]
fn an_entity_expectation_that_asserts_nothing_is_refused() {
    let text = valid_v1().replace(
        "\"final_tick\": 4, \"entities\": 1",
        "\"entity\": [ { \"id\": 7 } ]",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("assert.entity[0]"), "{err}");
}

#[test]
fn a_duplicate_entity_expectation_is_refused_naming_the_field() {
    let text = valid_v1().replace(
        "\"final_tick\": 4, \"entities\": 1",
        "\"entity\": [ { \"id\": 7, \"owner\": 1 }, { \"id\": 7, \"owner\": 2 } ]",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("assert.entity[1].id"), "{err}");
    assert!(err.contains("repeats entity 7"), "{err}");
}

/// `"target": null` and an omitted `target` are different assertions; the doubled option is
/// what keeps them apart.
#[test]
fn a_null_target_is_distinguishable_from_an_omitted_one() {
    let both = valid_v1().replace(
        "\"final_tick\": 4, \"entities\": 1",
        "\"entity\": [ { \"id\": 1, \"target\": null, \"owner\": 1 }, { \"id\": 2, \"owner\": 1 } ]",
    );
    let scenario = ScenarioFile::parse(&both).unwrap();
    assert_eq!(scenario.assert.entity[0].target, Some(None));
    assert_eq!(scenario.assert.entity[1].target, None);
}

#[test]
fn a_scenario_over_the_tick_ceiling_is_refused_naming_the_field() {
    let text = valid_v1().replace(
        "\"ticks\": 4,",
        &format!("\"ticks\": {},", MAX_SCENARIO_TICKS + 1),
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("'ticks'"), "{err}");
    assert!(err.contains("maximum"), "{err}");
}

#[test]
fn an_empty_map_is_refused_naming_the_field() {
    let text = valid_v1().replace("\"map\": \"m\",", "\"map\": \"\",");
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("'map'"), "{err}");
}

#[test]
fn an_over_long_map_is_refused_naming_the_field() {
    let long = "m".repeat(MAX_MAP_ID_BYTES + 1);
    let text = valid_v1().replace("\"map\": \"m\",", &format!("\"map\": \"{long}\","));
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("'map'"), "{err}");
    assert!(err.contains("maximum"), "{err}");
}

/// The size bound is checked against the file's metadata, before any bytes are read.
#[test]
fn read_bounded_refuses_a_directory_and_an_over_large_file() {
    let dir = std::env::temp_dir().join(format!("sf-testkit-rb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    assert!(read_bounded(&dir).is_err(), "a directory is not a scenario");

    let big = dir.join("big.scenario.json");
    let file = std::fs::File::create(&big).unwrap();
    file.set_len(MAX_SCENARIO_BYTES + 1).unwrap();
    drop(file);
    let err = read_bounded(&big).unwrap_err();
    assert_eq!(err.kind(), sf_core::error::ErrorKind::Limit);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- T9.5: the influence/visibility assertions and the synthetic grid -----------------------

/// An influence or visibility assertion is an assertion: a file that carries only one is not
/// refused as empty, and its fields round-trip.
#[test]
fn an_influence_or_visibility_assertion_alone_is_not_an_empty_assert() {
    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"influence\": [ { \"owner\": 1, \"x\": 2, \"y\": 4, \"value\": 13 } ] }",
    );
    let scenario = ScenarioFile::parse(&text).unwrap();
    assert!(!scenario.assert.is_empty());
    assert_eq!(scenario.assert.influence.len(), 1);
    assert_eq!(scenario.assert.influence[0].owner, 1);
    assert_eq!(scenario.assert.influence[0].value, 13);

    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"visibility\": [ \
           { \"owner\": 1, \"x\": 8, \"y\": 4, \"visible\": false, \"explored\": false } ] }",
    );
    let scenario = ScenarioFile::parse(&text).unwrap();
    assert!(!scenario.assert.is_empty());
    assert_eq!(scenario.assert.visibility.len(), 1);
    assert!(!scenario.assert.visibility[0].visible);
    assert_eq!(scenario.assert.visibility[0].explored, Some(false));

    // An omitted `explored` asserts nothing about the fog, which is a different assertion.
    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"visibility\": [ { \"owner\": 1, \"x\": 8, \"y\": 4, \"visible\": true } ] }",
    );
    let scenario = ScenarioFile::parse(&text).unwrap();
    assert_eq!(scenario.assert.visibility[0].explored, None);
}

/// The synthetic grid is an optional, additive field: absent by default, carried when present,
/// and its own shape is left to `sim.world.create`.
#[test]
fn the_synthetic_grid_is_optional_and_travels_with_the_file() {
    let scenario = ScenarioFile::parse(&valid_v1()).unwrap();
    assert!(scenario.grid.is_none(), "absent means the grid-less probe");

    let text = valid_v1().replace(
        "\"map\": \"m\",",
        "\"map\": \"m\", \"grid\": { \"width\": 12, \"height\": 12, \"base_height\": 10 },",
    );
    let scenario = ScenarioFile::parse(&text).unwrap();
    assert_eq!(
        scenario.grid.as_ref().and_then(|g| g.get("width")),
        Some(&serde_json::json!(12))
    );
}

#[test]
fn an_influence_expectation_that_cannot_hold_is_refused() {
    let with = |block: &str| {
        valid_v1().replace(
            "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
            &format!("\"assert\": {{ \"influence\": [ {{ {block} }} ] }}"),
        )
    };
    let err = ScenarioFile::parse(&with("\"owner\": 0, \"x\": 1, \"y\": 1, \"value\": 1"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("assert.influence[0].owner"), "{err}");
    assert!(err.contains("no owner"), "{err}");

    let err = ScenarioFile::parse(&with("\"owner\": 1, \"x\": 1, \"y\": 1, \"value\": -1"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("assert.influence[0].value"), "{err}");

    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"influence\": [ \
           { \"owner\": 1, \"x\": 2, \"y\": 4, \"value\": 1 }, \
           { \"owner\": 1, \"x\": 2, \"y\": 4, \"value\": 2 } ] }",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("assert.influence[1]"), "{err}");
    assert!(err.contains("repeats owner 1 at (2, 4)"), "{err}");

    // A misspelled field is refused rather than ignored.
    let err = ScenarioFile::parse(&with(
        "\"owner\": 1, \"x\": 1, \"y\": 1, \"value\": 1, \"amount\": 1",
    ))
    .unwrap_err()
    .to_string();
    assert!(err.contains("unknown field"), "{err}");
}

#[test]
fn a_visibility_expectation_that_repeats_a_cell_is_refused() {
    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"visibility\": [ \
           { \"owner\": 1, \"x\": 2, \"y\": 4, \"visible\": true }, \
           { \"owner\": 1, \"x\": 2, \"y\": 4, \"visible\": false } ] }",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("assert.visibility[1]"), "{err}");
    assert!(err.contains("repeats owner 1 at (2, 4)"), "{err}");

    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"visibility\": [ { \"owner\": 0, \"x\": 1, \"y\": 1, \"visible\": true } ] }",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("assert.visibility[0].owner"), "{err}");
}

/// A combat expectation is an assertion: a file that carries only one is not refused as empty, and
/// each way it cannot hold is refused naming the field.
#[test]
fn a_combat_expectation_parses_and_is_validated() {
    let with = |block: &str| {
        valid_v1().replace(
            "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
            &format!("\"assert\": {{ \"combat\": [ {{ {block} }} ] }}"),
        )
    };

    // A full row parses and carries every field; an omitted field asserts nothing.
    let scenario = ScenarioFile::parse(&with(
        "\"entity\": 2, \"life\": 38, \"dead\": false, \"hits\": 7, \"misses\": 1, \
         \"damage_dealt\": 42, \"casting\": false, \"cooldown_remaining\": 8",
    ))
    .expect("a combat expectation parses");
    assert!(!scenario.assert.is_empty());
    assert_eq!(scenario.assert.combat.len(), 1);
    let row = &scenario.assert.combat[0];
    assert_eq!(row.entity, 2);
    assert_eq!(row.life, Some(38));
    assert_eq!(row.dead, Some(false));
    assert_eq!(row.hits, Some(7));
    assert_eq!(row.misses, Some(1));
    assert_eq!(row.damage_dealt, Some(42));
    assert_eq!(row.casting, Some(false));
    assert_eq!(row.cooldown_remaining, Some(8));

    // A minimal row: only a life, and nothing else asserted.
    let scenario = ScenarioFile::parse(&with("\"entity\": 3, \"life\": 20")).expect("minimal");
    let row = &scenario.assert.combat[0];
    assert_eq!(row.life, Some(20));
    assert_eq!(row.dead, None);
    assert_eq!(row.hits, None);

    // A row that asserts nothing.
    let err = ScenarioFile::parse(&with("\"entity\": 4"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("assert.combat[0]"), "{err}");
    assert!(err.contains("asserts nothing"), "{err}");

    // Negative counts.
    for (field, block) in [
        ("life", "\"entity\": 1, \"life\": -1"),
        ("hits", "\"entity\": 1, \"hits\": -1"),
        ("misses", "\"entity\": 1, \"misses\": -1"),
        ("damage_dealt", "\"entity\": 1, \"damage_dealt\": -1"),
        (
            "cooldown_remaining",
            "\"entity\": 1, \"cooldown_remaining\": -1",
        ),
    ] {
        let err = ScenarioFile::parse(&with(block)).unwrap_err().to_string();
        assert!(err.contains(&format!("assert.combat[0].{field}")), "{err}");
        assert!(err.contains("cannot be negative"), "{err}");
    }

    // A misspelled field is refused rather than ignored.
    let err = ScenarioFile::parse(&with("\"entity\": 1, \"hp\": 3"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("unknown field"), "{err}");

    // Each entity may be expected once.
    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"combat\": [ \
           { \"entity\": 1, \"life\": 1 }, \
           { \"entity\": 1, \"life\": 2 } ] }",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("assert.combat[1].entity"), "{err}");
    assert!(err.contains("repeats entity 1"), "{err}");
}

/// An item expectation is an assertion: a file that carries only one is not refused as empty, and
/// each way it cannot hold is refused naming the field.
#[test]
fn an_item_expectation_parses_and_is_validated() {
    let with = |block: &str| {
        valid_v1().replace(
            "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
            &format!("\"assert\": {{ \"items\": [ {{ {block} }} ] }}"),
        )
    };

    // A full row parses and carries every field; an omitted field asserts nothing.
    let scenario = ScenarioFile::parse(&with(
        "\"entity\": 1, \"slot\": 0, \"item\": 900, \"count\": 2, \
         \"equipped_item\": 901, \"total_count\": 3, \"stacks\": 2",
    ))
    .expect("an item expectation parses");
    assert!(!scenario.assert.is_empty());
    assert_eq!(scenario.assert.items.len(), 1);
    let row = &scenario.assert.items[0];
    assert_eq!(row.entity, 1);
    assert_eq!(row.slot, Some(0));
    assert_eq!(row.item, Some(900));
    assert_eq!(row.count, Some(2));
    assert_eq!(row.equipped_item, Some(Some(901)));
    assert_eq!(row.total_count, Some(3));
    assert_eq!(row.stacks, Some(2));

    // A present `null` equipped_item is "nothing equipped", not "assert nothing".
    let scenario = ScenarioFile::parse(&with("\"entity\": 1, \"equipped_item\": null"))
        .expect("a null equipped item parses");
    assert_eq!(scenario.assert.items[0].equipped_item, Some(None));

    // A row that asserts nothing.
    let err = ScenarioFile::parse(&with("\"entity\": 4"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("assert.items[0]"), "{err}");
    assert!(err.contains("asserts nothing"), "{err}");

    // An item or a count without a slot has nothing to be about.
    for block in [
        "\"entity\": 1, \"item\": 900",
        "\"entity\": 1, \"count\": 2",
    ] {
        let err = ScenarioFile::parse(&with(block)).unwrap_err().to_string();
        assert!(err.contains("without a slot"), "{err}");
    }

    // Negative counts.
    for (field, block) in [
        ("count", "\"entity\": 1, \"slot\": 0, \"count\": -1"),
        ("total_count", "\"entity\": 1, \"total_count\": -1"),
        ("stacks", "\"entity\": 1, \"stacks\": -1"),
    ] {
        let err = ScenarioFile::parse(&with(block)).unwrap_err().to_string();
        assert!(err.contains(&format!("assert.items[0].{field}")), "{err}");
        assert!(err.contains("cannot be negative"), "{err}");
    }

    // A misspelled field is refused rather than ignored.
    let err = ScenarioFile::parse(&with("\"entity\": 1, \"slot\": 0, \"quantity\": 3"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("unknown field"), "{err}");

    // Several rows may name one figure, but a slot may be asserted only once.
    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"items\": [ \
           { \"entity\": 1, \"slot\": 0, \"item\": 1 }, \
           { \"entity\": 1, \"slot\": 0, \"item\": 2 } ] }",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("assert.items[1].slot"), "{err}");
    assert!(err.contains("repeats slot 0"), "{err}");

    // Two different slots for one figure are fine.
    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"items\": [ \
           { \"entity\": 1, \"slot\": 0, \"item\": 1 }, \
           { \"entity\": 1, \"slot\": 1, \"item\": 2 } ] }",
    );
    ScenarioFile::parse(&text).expect("two slots for one figure parse");
}

/// An AI expectation is an assertion: a file that carries only one is not refused as empty, its
/// doubled `reason` expresses "still active" with a present `null`, and every way it cannot hold is
/// refused naming the field. The vocabulary is the simulator's own status and reason names.
#[test]
fn an_ai_expectation_parses_and_is_validated() {
    let with = |block: &str| {
        valid_v1().replace(
            "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
            &format!("\"assert\": {{ \"ai\": [ {{ {block} }} ] }}"),
        )
    };

    let scenario = ScenarioFile::parse(&with(
        "\"owner\": 1, \"status\": \"reached\", \"reason\": \"goal_reached\", \
         \"commands_issued\": 4, \"refusals\": 0",
    ))
    .expect("an AI expectation parses");
    assert!(!scenario.assert.is_empty());
    assert_eq!(scenario.assert.ai.len(), 1);
    let row = &scenario.assert.ai[0];
    assert_eq!(row.owner, 1);
    assert_eq!(row.status.as_deref(), Some("reached"));
    assert_eq!(row.reason, Some(Some("goal_reached".to_string())));
    assert_eq!(row.commands_issued, Some(4));
    assert_eq!(row.refusals, Some(0));

    // A present `null` reason is "the plan has no reason" (it is still active), not "assert
    // nothing".
    let scenario =
        ScenarioFile::parse(&with("\"owner\": 1, \"reason\": null")).expect("a null reason parses");
    assert_eq!(scenario.assert.ai[0].reason, Some(None));

    // A row that asserts nothing.
    let err = ScenarioFile::parse(&with("\"owner\": 3"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("assert.ai[0]"), "{err}");
    assert!(err.contains("asserts nothing"), "{err}");

    // Owner 0 is no owner.
    let err = ScenarioFile::parse(&with("\"owner\": 0, \"status\": \"reached\""))
        .unwrap_err()
        .to_string();
    assert!(err.contains("which is no owner"), "{err}");

    // A status or a reason the simulator cannot report.
    let err = ScenarioFile::parse(&with("\"owner\": 1, \"status\": \"victorious\""))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("known statuses are active, reached, stalled"),
        "{err}"
    );
    let err = ScenarioFile::parse(&with("\"owner\": 1, \"reason\": \"because\""))
        .unwrap_err()
        .to_string();
    assert!(err.contains("known reasons are goal_reached"), "{err}");

    // Negative command counts.
    for field in ["commands_issued", "refusals"] {
        let err = ScenarioFile::parse(&with(&format!("\"owner\": 1, \"{field}\": -1")))
            .unwrap_err()
            .to_string();
        assert!(err.contains(&format!("assert.ai[0].{field}")), "{err}");
        assert!(err.contains("cannot be negative"), "{err}");
    }

    // A misspelled field is refused rather than ignored, and each owner may be expected once.
    let err = ScenarioFile::parse(&with("\"owner\": 1, \"state\": \"reached\""))
        .unwrap_err()
        .to_string();
    assert!(err.contains("unknown field"), "{err}");
    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"ai\": [ \
           { \"owner\": 1, \"status\": \"reached\" }, \
           { \"owner\": 1, \"status\": \"stalled\" } ] }",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("assert.ai[1].owner"), "{err}");
    assert!(err.contains("repeats owner 1"), "{err}");
}

/// The quest assertion kinds (`assert.quest`, `assert.quest_chain`) parse into their documented
/// shape, refuse a state outside the vocabulary, a row that asserts nothing, a duplicate id, a
/// stage past the count, a misspelled field, and a negative award.
#[test]
fn a_quest_expectation_parses_and_is_validated() {
    let with = |block: &str| {
        valid_v1().replace(
            "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
            &format!("\"assert\": {{ \"quest\": [ {{ {block} }} ] }}"),
        )
    };
    let with_chain = |block: &str| {
        valid_v1().replace(
            "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
            &format!("\"assert\": {{ \"quest_chain\": [ {{ {block} }} ] }}"),
        )
    };

    let scenario = ScenarioFile::parse(&with(
        "\"quest\": 453, \"state\": \"solved\", \"parent\": 0, \"sort_order\": 0",
    ))
    .expect("a quest expectation parses");
    assert!(!scenario.assert.is_empty());
    assert_eq!(scenario.assert.quest.len(), 1);
    let row = &scenario.assert.quest[0];
    assert_eq!(row.quest, 453);
    assert_eq!(row.state, Some(Some("solved".to_string())));
    assert_eq!(row.parent, Some(0));
    assert_eq!(row.sort_order, Some(0));

    // A present `null` state is "the row is absent", which is an assertion with teeth.
    let scenario =
        ScenarioFile::parse(&with("\"quest\": 453, \"state\": null")).expect("a null state parses");
    assert_eq!(scenario.assert.quest[0].state, Some(None));

    let scenario = ScenarioFile::parse(&with_chain(
        "\"quest\": 453, \"stage\": 2, \"stages\": 2, \"solved\": true, \"awarded_xp\": 30, \
         \"awarded_items\": 0",
    ))
    .expect("a quest-chain expectation parses");
    let chain = &scenario.assert.quest_chain[0];
    assert_eq!(chain.quest, 453);
    assert_eq!(chain.stage, Some(2));
    assert_eq!(chain.stages, Some(2));
    assert_eq!(chain.solved, Some(true));
    assert_eq!(chain.awarded_xp, Some(30));
    assert_eq!(chain.awarded_items, Some(0));

    // Quest 0 is not a quest, a row that asserts nothing, an unknown state, a misspelled field.
    let err = ScenarioFile::parse(&with("\"quest\": 0, \"state\": \"solved\""))
        .unwrap_err()
        .to_string();
    assert!(err.contains("which is not a quest"), "{err}");
    let err = ScenarioFile::parse(&with("\"quest\": 3"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("asserts nothing about quest 3"), "{err}");
    let err = ScenarioFile::parse(&with("\"quest\": 1, \"state\": \"victorious\""))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("known states are unknown, unsolvable, known, active, solved"),
        "{err}"
    );
    let err = ScenarioFile::parse(&with("\"quest\": 1, \"mood\": \"happy\""))
        .unwrap_err()
        .to_string();
    assert!(err.contains("unknown field `mood`"), "{err}");

    // A stage past the count, a negative award, and a repeated chain.
    let err = ScenarioFile::parse(&with_chain("\"quest\": 1, \"stage\": 3, \"stages\": 2"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("past the chain's 2 stages"), "{err}");
    let err = ScenarioFile::parse(&with_chain("\"quest\": 1, \"awarded_xp\": -1"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("cannot be negative"), "{err}");
    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        "\"assert\": { \"quest_chain\": [ \
           { \"quest\": 1, \"solved\": true }, \
           { \"quest\": 1, \"solved\": false } ] }",
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("repeats quest 1"), "{err}");
}

/// The assertion lists are bounded, so one file cannot ask for unbounded work.
#[test]
fn an_over_long_assertion_list_is_refused() {
    let rows: Vec<String> = (0..=MAX_SCENARIO_ASSERTIONS)
        .map(|i| {
            format!(
                "{{ \"owner\": 1, \"x\": {}, \"y\": 0, \"value\": 0 }}",
                i % 4096
            )
        })
        .collect();
    let text = valid_v1().replace(
        "\"assert\": { \"final_tick\": 4, \"entities\": 1 }",
        &format!("\"assert\": {{ \"influence\": [ {} ] }}", rows.join(", ")),
    );
    let err = ScenarioFile::parse(&text).unwrap_err().to_string();
    assert!(err.contains("assert.influence"), "{err}");
    assert!(err.contains("maximum"), "{err}");
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-testkit — the harness both the tests and the agents drive
//! (`docs/AGENT_SURFACE.md`).
//!
//! Layer 1. A **scenario** is a file: seed + an ordered list of steps. Running it produces
//! a deterministic [`RunReport`] whose replay hash is the acceptance signal. The hash folds
//! the canonical serialisation of every step, so a changed input — or a non-deterministic
//! run — moves it.
//!
//! The v1 scenario file ([`ScenarioFile`], T17.8) is the format the runner executes; this
//! crate owns the format and its validation, and the runner lives above it in `sfkit` because
//! executing it needs the simulator (`docs/ARCHITECTURE.md` §2).

pub mod cutscenes;
pub mod eventlog;
pub mod manifest;
pub mod report;
pub mod scenario;
pub mod shared;
pub mod slots;
pub mod warm;
pub mod warmrule;

pub use scenario::{
    run, run_file, Assertions, BuildingExpectation, CombatExpectation, EntityExpectation,
    InfluenceExpectation, InputEntry, ItemExpectation, ResourceExpectation, ResourceRef, RunReport,
    Scenario, ScenarioFile, Step, VisibilityExpectation, MAX_SCENARIO_ASSERTIONS,
    MAX_SCENARIO_BYTES, MAX_SCENARIO_ENTRIES, MAX_SCENARIO_TICKS, SCHEMA_V1,
};

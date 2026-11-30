// SPDX-License-Identifier: GPL-3.0-or-later
//! The execution census's classifier: one instrument for "where did a chunk stop".
//!
//! WP-06's census and every census after it (waves S, T, U, V, W, X) classify a chunk's outcome
//! by the **error its run raised**, not by a marker the instrument prints. The categories are
//! therefore a fact about the runtime's own messages; this module is the single place that maps
//! one to the other, so a census in another crate (WP-10f's `SimHost` census lives in
//! `apps/sfkit`, layer 5) measures with the same reading rules instead of a copy of them.
//!
//! **What the categories mean** — each is a *placement of the stop*, not a quality label:
//!
//! | category | the run stopped because |
//! |---|---|
//! | [`Category::Executed`] | it returned inside the instruction budget |
//! | [`Category::NeedsHost`] | a global it read is nil (a host name, or a name another chunk defines) |
//! | [`Category::NeedsRegister`] | a tolua declaration with no implementation was called |
//! | [`Category::RefusedArity`] | a host call's count disagreed with the decoded declaration |
//! | [`Category::HostShapeMismatch`] | a placeholder was used as a shape it is not |
//! | [`Category::RuntimeError`] | any other run-time error (including a host's own named refusal) |
//! | [`Category::Budget`] | it exceeded the instruction budget |
//! | [`Category::Depth`] | it exceeded the call-depth guard |
//! | [`Category::LoadRefused`] | it did not undump |
//!
//! **The distinction that matters to a test.** `RuntimeError` is where a *binding* puts its
//! refusals: a host that answers "figure 5938 is not bound to an entity" turns a chunk that
//! used to run silently against a stub into one that stops loudly. That is a movement in the
//! table, and the reason string keeps it separable (`evidence/wave-y-10f-simhost.md` §4).
//!
//! Nothing here reads the clock or the environment; `classify` is a pure function of an error.

use sf_lua::error::LuaErrorKind;
use sf_lua::{LuaError, Value};

/// One chunk's outcome in an execution census.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    /// Ran to completion inside the budget.
    Executed,
    /// Stopped at a call/index of a value the environment does not provide.
    NeedsHost,
    /// The tolua register's declaration has no implementation ("script API not bound yet").
    NeedsRegister,
    /// A host call's argument count disagreed with the decoded declared arity.
    RefusedArity,
    /// A placeholder value was used as something it is not (a function indexed, a number
    /// called, ...): the name exists but its *shape* is not the engine's.
    HostShapeMismatch,
    /// Stopped at another run-time error - including a binding's own named refusal.
    RuntimeError,
    /// Exceeded the instruction budget.
    Budget,
    /// Exceeded the call-depth guard.
    Depth,
    /// The chunk did not load.
    LoadRefused,
}

impl Category {
    /// The category as a word for a report. Stable: the published census tables use these.
    pub fn label(self) -> &'static str {
        match self {
            Category::Executed => "executed",
            Category::NeedsHost => "needs_host_binding",
            Category::NeedsRegister => "needs_register_binding",
            Category::RefusedArity => "refused_arity",
            Category::HostShapeMismatch => "needs_host_semantics",
            Category::RuntimeError => "runtime_error",
            Category::Budget => "refused_budget",
            Category::Depth => "refused_depth",
            Category::LoadRefused => "refused_load",
        }
    }

    /// Every category, in the order the published tables print them.
    pub const ALL: [Category; 9] = [
        Category::Executed,
        Category::NeedsHost,
        Category::NeedsRegister,
        Category::RefusedArity,
        Category::HostShapeMismatch,
        Category::RuntimeError,
        Category::Budget,
        Category::Depth,
        Category::LoadRefused,
    ];
}

/// The first line of an error message: the phrase the categories are keyed on.
pub fn first_line(message: &str) -> String {
    message.lines().next().unwrap_or(message).to_string()
}

/// Classify a run failure into its category and the phrase that decided it.
pub fn classify(err: &LuaError) -> (Category, String) {
    let m = err.message.as_str();
    if err.kind == LuaErrorKind::Limit && m.contains("step budget") {
        return (Category::Budget, m.to_string());
    }
    if err.kind == LuaErrorKind::Limit {
        return (Category::Depth, m.to_string());
    }
    if m.starts_with("script API not bound yet") {
        return (Category::NeedsRegister, first_line(m));
    }
    if m.starts_with("bad argument count to") {
        return (Category::RefusedArity, first_line(m));
    }
    if m.starts_with("attempt to index a function value")
        || m.starts_with("attempt to index a number value")
        || m.starts_with("attempt to call a number value")
        || m.starts_with("attempt to index a string value")
        || m.starts_with("attempt to perform arithmetic on a function value")
        || m.starts_with("attempt to perform arithmetic on a table value")
    {
        // The shapes a *placeholder* produces when the corpus wanted something else. A script
        // can produce these from its own values too; a census's cross-pass table separates the
        // chunks a host made worse from those that were already failing.
        return (Category::HostShapeMismatch, first_line(m));
    }
    if m.starts_with("attempt to call a nil value")
        || m.starts_with("attempt to index a nil value")
        || m.starts_with("attempt to index global")
    {
        return (Category::NeedsHost, first_line(m));
    }
    (Category::RuntimeError, first_line(m))
}

/// The outcome of one run: the category and the phrase behind it (`""` when it ran).
pub fn outcome_of(result: sf_lua::R<Vec<Value>>) -> (Category, String) {
    match result {
        Ok(_) => (Category::Executed, String::new()),
        Err(e) => classify(&e),
    }
}

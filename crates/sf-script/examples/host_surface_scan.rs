// SPDX-License-Identifier: GPL-3.0-or-later
//! Generate `src/host_surface_table.rs`: the unresolved-global surface the engine provides.
//!
//! The derivation itself lives in the library (`sf_script::host_scan`), so this example and the
//! table's corpus test (`tests/host_corpus.rs`) run **one** instrument: this file only walks the
//! installation's PAK archives (through the `sf-io` dev-dependency) and formats the result as
//! Rust. What the derivation does, and why each shape decision is a use fact, is documented on
//! [`sf_script::host_scan`] and restated in the generated file's header.
//!
//! Run from `Rust/` (stdout is the generated file; the summary goes to stderr):
//!
//! ```text
//!     cargo run -q -p sf-script --example host_surface_scan --release > crates\sf-script\src\host_surface_table.rs
//! ```
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::uninlined_format_args
)]

mod common;

use sf_script::host::HostShape;
use sf_script::host_scan::{derive, Derived, SurfaceScan};

fn main() {
    let install = common::install_root();
    if !install.is_dir() {
        eprintln!(
            "skip: install root {} is absent (set SPELLFORCE_INSTALL)",
            install.display()
        );
        std::process::exit(2);
    }
    let corpus = common::collect_chunks(&install);
    let sources = common::source_root();
    let scan = derive(&corpus.chunks, &sources);

    let functions = count(&scan, HostShape::Function);
    let tables = count(&scan, HostShape::Table);
    let scalars = count(&scan, HostShape::Scalar);
    assert_eq!(functions + tables + scalars, scan.entries.len());

    eprintln!("== host-surface scan ==");
    eprintln!(
        "population: {} distinct compiled chunks ({} source-shaped entries, {} unreadable, {} undump failures), {} instruction words",
        corpus.chunks.len(),
        corpus.source_entries,
        corpus.unreadable,
        scan.load_failures,
        scan.words
    );
    eprintln!(
        "stdlib: {} globals; globals read: {}; written: {}; unresolved: {}",
        scan.stdlib,
        scan.reads,
        scan.writes,
        scan.entries.len()
    );
    eprintln!(
        "sources: {} files walked, {} parsed, {} read/parse failures (root {})",
        scan.sources.files,
        scan.sources.parsed,
        scan.sources.failed,
        sources.display()
    );
    eprintln!(
        "shapes: {} functions, {} tables, {} scalars; {} mixed (call+index); {} with no source \
         evidence (bytecode fallback); {} also carried by the tolua register ({} free functions, \
         {} class tables)",
        functions,
        tables,
        scalars,
        scan.mixed,
        scan.without_source_evidence,
        scan.register_names + scan.register_classes,
        scan.register_names,
        scan.register_classes
    );

    print!("{}", render(&scan, functions, tables, scalars));
}

fn count(scan: &SurfaceScan, shape: HostShape) -> usize {
    scan.entries
        .iter()
        .filter(|entry| entry.shape == shape)
        .count()
}

fn render(scan: &SurfaceScan, functions: usize, tables: usize, scalars: usize) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        r#"//! The engine host surface the shipped scripts reference and nothing provides: as data.
//!
//! GENERATED FILE - do not hand-edit. Regenerate from `Rust/` with:
//!
//! ```text
//!     cargo run -q -p sf-script --example host_surface_scan --release > crates\sf-script\src\host_surface_table.rs
//! ```
//!
//! **What this is.** The shipped compiled chunks read {reads} distinct globals and write {writes};
//! the standard library defines {stdlib}. A read of a name that is neither a standard-library
//! global nor written by any shipped chunk is an *unresolved global*: an engine host binding, or
//! a global a script defines only dynamically (a name a static scan cannot see). That set -
//! **{names} names** - is the population here, and the derivation is
//! `sf_script::host_scan::derive`: the same function the execution census's static scan uses, so
//! the two agree by construction; `tests/host_corpus.rs` re-derives it from the installation and
//! requires an exact match.
//!
//! **Shape is a use fact, not a guess.** `calls` / `indexes` / `values` count the positions the
//! official sources read the name in: a call's callee, an index's base (`name.field`,
//! `name:method(...)`), or anywhere else. The parser resolves locals, so a counted reference is
//! a global reference in that file. A name with no source use falls back to the bytecode
//! instruction immediately after its load, and says so per entry (`evidence`: `source`,
//! `instruction`, or `none`).
//!
//! A name's `reads` is its `OP_GETGLOBAL` occurrence count across the shipped bytecode: the
//! population weight, not a behavioural claim.
//!
//! **No name here was invented.** Every entry comes from a load in a shipped chunk. The
//! `register` column is the tolua register's free-function address when the register carries the
//! same spelling (those names already have a home in `ScriptServer`; the host layer leaves them
//! alone after installation and reuses the register's decoded arity for the call check), and
//! `register_class` names a register class whose table is installed as a global.
"#,
        reads = scan.reads,
        writes = scan.writes,
        stdlib = scan.stdlib,
        names = scan.entries.len()
    ));
    out.push('\n');
    out.push_str("use crate::host::HostShape;\n\n");
    out.push_str(
        "/// One unresolved global: how the corpus uses it, and whether the register also carries it.\n",
    );
    out.push_str("#[derive(Clone, Copy, Debug, PartialEq, Eq)]\n");
    out.push_str("pub struct HostEntry {\n");
    out.push_str(
        "    /// The global's spelling, byte for byte as the compiled chunk carries it.\n",
    );
    out.push_str("    pub name: &'static str,\n");
    out.push_str("    /// The shape the corpus's use of the name asks for.\n");
    out.push_str("    pub shape: HostShape,\n");
    out.push_str("    /// Where the shape came from: `source`, `instruction`, or `none`.\n");
    out.push_str("    pub evidence: &'static str,\n");
    out.push_str("    /// `OP_GETGLOBAL` occurrences across the shipped compiled chunks.\n");
    out.push_str("    pub reads: u32,\n");
    out.push_str("    /// Call positions in the official sources (`name(...)`).\n");
    out.push_str("    pub calls: u32,\n");
    out.push_str(
        "    /// Index-base positions in the official sources (`name.field`, `name[key]`,\n",
    );
    out.push_str("    /// `name:method(...)`).\n");
    out.push_str("    pub indexes: u32,\n");
    out.push_str(
        "    /// Positions in the official sources that are neither a callee nor an index base.\n",
    );
    out.push_str("    pub values: u32,\n");
    out.push_str(
        "    /// The tolua register's address when it carries this spelling as a free function.\n",
    );
    out.push_str("    pub register: Option<u32>,\n");
    out.push_str(
        "    /// The tolua register's class name when it carries this spelling as a class table.\n",
    );
    out.push_str("    pub register_class: Option<&'static str>,\n");
    out.push_str("}\n\n");

    out.push_str(&format!(
        "/// Unresolved globals: neither a standard-library global nor written by any shipped chunk.\npub const HOST_NAMES: usize = {};\n",
        scan.entries.len()
    ));
    out.push_str(&format!(
        "/// Entries the corpus calls (and does not index).\npub const HOST_FUNCTIONS: usize = {functions};\n"
    ));
    out.push_str(&format!(
        "/// Entries the corpus indexes (and does not call).\npub const HOST_TABLES: usize = {tables};\n"
    ));
    out.push_str(&format!(
        "/// Entries the corpus only reads as a value.\npub const HOST_SCALARS: usize = {scalars};\n"
    ));
    out.push_str(&format!(
        "/// Entries used both as a callee and as an index base - one stub value cannot serve both.\npub const HOST_MIXED: usize = {};\n",
        scan.mixed
    ));
    out.push_str(&format!(
        "/// Entries whose shape is not backed by a source use (bytecode fallback or none).\npub const HOST_WITHOUT_SOURCE_EVIDENCE: usize = {};\n",
        scan.without_source_evidence
    ));
    out.push_str(&format!(
        "/// Entries the tolua register also carries as a free function.\npub const HOST_REGISTER_NAMES: usize = {};\n\n",
        scan.register_names
    ));
    out.push_str(&format!(
        "/// Entries the tolua register also carries as a class (its class table is a global).\npub const HOST_REGISTER_CLASSES: usize = {};\n\n",
        scan.register_classes
    ));

    out.push_str("/// Every unresolved global, in name order.\n#[rustfmt::skip]\n");
    out.push_str(&format!(
        "pub static HOST_SURFACE: [HostEntry; {}] = [\n",
        scan.entries.len()
    ));
    for entry in &scan.entries {
        out.push_str(&render_entry(entry));
    }
    out.push_str("];\n");

    out.push_str(
        r#"
/// What a set of entries contains, counted from a slice rather than from this file's constants -
/// so a test can count a seeded set and watch the numbers move (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostCensus {
    pub names: usize,
    pub functions: usize,
    pub tables: usize,
    pub scalars: usize,
    pub mixed: usize,
    pub register_names: usize,
    pub register_classes: usize,
    pub without_source_evidence: usize,
}

/// Count the entries in `entries`.
pub fn census(entries: &[HostEntry]) -> HostCensus {
    let mut census = HostCensus {
        names: entries.len(),
        functions: 0,
        tables: 0,
        scalars: 0,
        mixed: 0,
        register_names: 0,
        register_classes: 0,
        without_source_evidence: 0,
    };
    for entry in entries {
        match entry.shape {
            HostShape::Function => census.functions = census.functions.saturating_add(1),
            HostShape::Table => census.tables = census.tables.saturating_add(1),
            HostShape::Scalar => census.scalars = census.scalars.saturating_add(1),
        }
        if entry.calls > 0 && entry.indexes > 0 {
            census.mixed = census.mixed.saturating_add(1);
        }
        if entry.register.is_some() {
            census.register_names = census.register_names.saturating_add(1);
        }
        if entry.register_class.is_some() {
            census.register_classes = census.register_classes.saturating_add(1);
        }
        if entry.evidence != "source" {
            census.without_source_evidence = census.without_source_evidence.saturating_add(1);
        }
    }
    census
}
"#,
    );
    out
}

fn render_entry(entry: &Derived) -> String {
    let shape = match entry.shape {
        HostShape::Function => "HostShape::Function",
        HostShape::Table => "HostShape::Table",
        HostShape::Scalar => "HostShape::Scalar",
    };
    let register = match entry.register {
        Some(address) => format!("Some(0x{address:08x})"),
        None => "None".to_string(),
    };
    let register_class = match entry.register_class {
        Some(class) => format!("Some({class:?})"),
        None => "None".to_string(),
    };
    format!(
        "    HostEntry {{ name: {:?}, shape: {shape}, evidence: {:?}, reads: {}, calls: {}, indexes: {}, values: {}, register: {register}, register_class: {register_class} }},\n",
        entry.name, entry.evidence, entry.reads, entry.calls, entry.indexes, entry.values
    )
}

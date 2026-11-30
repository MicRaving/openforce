// SPDX-License-Identifier: GPL-3.0-or-later
//! Generate `src/member_surface_table.rs`: the members the corpus reads on the host tables.
//!
//! The derivation itself lives in the library (`sf_script::member_scan`), so this example, the
//! table's corpus test and the execution census run **one** instrument: this file only walks the
//! installation's PAK archives and the official source tree (through the `sf-io` dev-dependency)
//! and formats the result as Rust. The owners are read from the global surface rather than
//! written here: the table-shaped entries of [`sf_script::host::HOST_SURFACE`].
//!
//! Run from `Rust/` (stdout is the generated file; the summary goes to stderr):
//!
//! ```text
//!     cargo run -q -p sf-script --example member_surface_scan --release > crates\sf-script\src\member_surface_table.rs
//! ```
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::uninlined_format_args
)]

mod common;

use std::collections::BTreeSet;

use sf_script::host::{HostShape, MemberShape};
use sf_script::host_surface_table::HOST_SURFACE;
use sf_script::member_scan::{derive, DerivedMember, MemberScan};

fn main() {
    let install = common::install_root();
    if !install.is_dir() {
        eprintln!(
            "skip: install root {} is absent (set SPELLFORCE_INSTALL)",
            install.display()
        );
        std::process::exit(2);
    }
    let owners: BTreeSet<String> = HOST_SURFACE
        .iter()
        .filter(|entry| entry.shape == HostShape::Table)
        .map(|entry| entry.name.to_string())
        .collect();
    let corpus = common::collect_chunks(&install);
    let sources = common::source_root();
    let scan = derive(&owners, &sources, &corpus.chunks);

    eprintln!("== member-surface scan ==");
    eprintln!(
        "owners: {} table-shaped host globals; {} have at least one measured member; \
         {} distinct owner paths at any depth (deepest {} components)",
        scan.owners, scan.owners_with_members, scan.paths, scan.depth
    );
    eprintln!(
        "member entries: {} ({} methods, {} functions, {} tables, {} values); {} mixed \
         (called and indexed); {} without source evidence",
        scan.entries.len(),
        scan.methods,
        scan.functions,
        scan.tables,
        scan.scalars,
        scan.mixed,
        scan.without_source_evidence
    );
    eprintln!(
        "dynamic indexes on an owner (key is not a literal, so no spelling): {} over {} owners; \
         orphans (a path that skipped a level): {}",
        scan.dynamic_indexes, scan.dynamic_owners, scan.orphans
    );
    eprintln!(
        "written by a source and therefore excluded from the surface: {} members ({} of them \
         never read)",
        scan.written, scan.written_only
    );
    eprintln!(
        "sources: {} files walked, {} parsed, {} read/parse failures (root {})",
        scan.sources.files,
        scan.sources.parsed,
        scan.sources.failed,
        sources.display()
    );
    eprintln!(
        "compiled chunks: {} ({} undump failures) - the bytecode column",
        corpus.chunks.len(),
        scan.load_failures
    );
    eprintln!(
        "members the tolua register also carries as class methods: {}",
        scan.register_members
    );

    print!("{}", render(&scan));
}

fn render(scan: &MemberScan) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        r#"//! The members the shipped scripts read on the engine's host tables: as data.
//!
//! GENERATED FILE - do not hand-edit. Regenerate from `Rust/` with:
//!
//! ```text
//!     cargo run -q -p sf-script --example member_surface_scan --release > crates\sf-script\src\member_surface_table.rs
//! ```
//!
//! **What this is.** The global surface (`host_surface_table.rs`) stops one level above the
//! engine's real API: `CGdsFigureAlive` is a *class table*, and the corpus reaches it through
//! `CGdsFigureAlive:new(...)`. This table is that second level, derived by
//! `sf_script::member_scan::derive` from the same corpus: **{entries} members** of the
//! {owners} table-shaped host globals, at {paths} owner paths (deepest {depth} components).
//!
//! **Two instruments, both reported.** `reads` is the `OP_GETDOTTED` / `OP_PUSHSELF` occurrence
//! count in the shipped compiled chunks, where the member instruction immediately follows its
//! owner's load; `calls` / `method_calls` / `indexes` / `values` are positions in the 10,523
//! official sources. The two corpora drift (104 scripts), so neither is the other's authority
//! and both columns are evidence.
//!
//! **Shape is a use fact.** `MemberShape::Method` is `receiver:name(...)`; `Function` is a call
//! through `.` or `[key]`; `Table` is an index base; `Scalar` is only read as a value. A member
//! used both as a callee and as an index base takes the callable shape and is counted as
//! `mixed`. `evidence` says whether the shape came from the sources or from the instruction
//! after the load (`source` / `instruction` / `none`).
//!
//! **No member here was invented.** A spelling enters this table only because a source line or
//! a shipped chunk names it. A member a source **writes** (`t.f = ...`, `function t.f()`) is that
//! script's own member and is excluded - {written} such members were found, {written_only} of
//! them never read - exactly as the global scan subtracts every name a chunk writes. An unknown
//! member stays nil (a named refusal at `HostApi`, never an invented field). A key that is not a
//! string literal (`t[k]`, {dynamic} occurrences over {dynamic_owners} owner paths) has no
//! measurable spelling and is not in the table at all.
//!
//! `register` is the tolua register's class-method address when the register carries the same
//! class and member spelling; such a member reuses the register's decoded arity for its call
//! check ({registered} members). Every other member's arity is unknown, and none is invented.
"#,
        entries = scan.entries.len(),
        owners = scan.owners,
        paths = scan.paths,
        depth = scan.depth,
        dynamic = scan.dynamic_indexes,
        dynamic_owners = scan.dynamic_owners,
        registered = scan.register_members,
        written = scan.written,
        written_only = scan.written_only
    ));
    out.push('\n');
    out.push_str("use crate::host::MemberShape;\n\n");
    out.push_str("/// One member of a host table: how the corpus uses it.\n");
    out.push_str("#[derive(Clone, Copy, Debug, PartialEq, Eq)]\n");
    out.push_str("pub struct MemberEntry {\n");
    out.push_str("    /// The owner's path: a host table name, or a dotted path into one.\n");
    out.push_str("    pub owner: &'static str,\n");
    out.push_str(
        "    /// The member's spelling, byte for byte as the source or chunk carries it.\n",
    );
    out.push_str("    pub name: &'static str,\n");
    out.push_str("    /// The shape the corpus's use of the member asks for.\n");
    out.push_str("    pub shape: MemberShape,\n");
    out.push_str("    /// Where the shape came from: `source`, `instruction`, or `none`.\n");
    out.push_str("    pub evidence: &'static str,\n");
    out.push_str("    /// `OP_GETDOTTED` / `OP_PUSHSELF` occurrences across the shipped chunks.\n");
    out.push_str("    pub reads: u32,\n");
    out.push_str("    /// Call positions in the official sources (`t.f(...)`, `t:f(...)`).\n");
    out.push_str("    pub calls: u32,\n");
    out.push_str(
        "    /// Of `calls`, the positions reached through `:` (the receiver is implicit).\n",
    );
    out.push_str("    pub method_calls: u32,\n");
    out.push_str("    /// Positions where the member is an index base (`t.f.x`, `t.f[k]`).\n");
    out.push_str("    pub indexes: u32,\n");
    out.push_str(
        "    /// Positions in the official sources that are neither a callee nor an index base.\n",
    );
    out.push_str("    pub values: u32,\n");
    out.push_str("    /// The tolua register's address when it carries this class and member.\n");
    out.push_str("    pub register: Option<u32>,\n");
    out.push_str("}\n\n");

    out.push_str(&format!(
        "/// Members of the table-shaped host globals, at any measured depth.\npub const MEMBER_ENTRIES: usize = {};\n",
        scan.entries.len()
    ));
    out.push_str(&format!(
        "/// Members reached through `:`.\npub const MEMBER_METHODS: usize = {};\n",
        scan.methods
    ));
    out.push_str(&format!(
        "/// Members called through `.` or `[key]`.\npub const MEMBER_FUNCTIONS: usize = {};\n",
        scan.functions
    ));
    out.push_str(&format!(
        "/// Members used as an index base.\npub const MEMBER_TABLES: usize = {};\n",
        scan.tables
    ));
    out.push_str(&format!(
        "/// Members only read as a value.\npub const MEMBER_SCALARS: usize = {};\n",
        scan.scalars
    ));
    out.push_str(&format!(
        "/// Distinct owner paths (a host table, or a path into one) with at least one member.\npub const MEMBER_OWNER_PATHS: usize = {};\n",
        scan.paths
    ));
    out.push_str(&format!(
        "/// The deepest owner path, in components.\npub const MEMBER_DEPTH: usize = {};\n",
        scan.depth
    ));
    out.push_str(&format!(
        "/// Members used as a callee and as an index base - one stub value cannot serve both.\npub const MEMBER_MIXED: usize = {};\n",
        scan.mixed
    ));
    out.push_str(&format!(
        "/// Members whose shape is not backed by a source use.\npub const MEMBER_WITHOUT_SOURCE_EVIDENCE: usize = {};\n",
        scan.without_source_evidence
    ));
    out.push_str(&format!(
        "/// Members the tolua register carries as a class method (with a decoded arity).\npub const MEMBER_REGISTERED: usize = {};\n",
        scan.register_members
    ));
    out.push_str(&format!(
        "/// Index expressions on an owner whose key is not a string literal: no spelling.\npub const MEMBER_DYNAMIC_INDEXES: u32 = {};\n\n",
        scan.dynamic_indexes
    ));

    out.push_str("/// Every measured member, in (owner, name) order.\n#[rustfmt::skip]\n");
    out.push_str(&format!(
        "pub static MEMBER_SURFACE: [MemberEntry; {}] = [\n",
        scan.entries.len()
    ));
    for entry in &scan.entries {
        out.push_str(&render_entry(entry));
    }
    out.push_str("];\n");

    out.push_str(
        r#"
/// The members of one owner path, which is a contiguous run of the sorted table.
pub fn members_of(owner: &str) -> &'static [MemberEntry] {
    let start = MEMBER_SURFACE.partition_point(|entry| entry.owner < owner);
    let end = MEMBER_SURFACE.partition_point(|entry| entry.owner <= owner);
    MEMBER_SURFACE.get(start..end).unwrap_or(&[])
}

/// The entry for one member, if the surface carries it.
pub fn find_member(owner: &str, name: &str) -> Option<&'static MemberEntry> {
    members_of(owner)
        .iter()
        .find(|entry| entry.name.as_bytes() == name.as_bytes())
}

/// What a set of member entries contains, counted from a slice rather than from this file's
/// constants - so a test can count a seeded set and watch the numbers move (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemberCensus {
    pub members: usize,
    pub methods: usize,
    pub functions: usize,
    pub tables: usize,
    pub scalars: usize,
    pub owner_paths: usize,
    pub mixed: usize,
    pub without_source_evidence: usize,
    pub registered: usize,
}

/// Count the entries in `entries`.
pub fn census(entries: &[MemberEntry]) -> MemberCensus {
    let mut census = MemberCensus {
        members: entries.len(),
        methods: 0,
        functions: 0,
        tables: 0,
        scalars: 0,
        owner_paths: 0,
        mixed: 0,
        without_source_evidence: 0,
        registered: 0,
    };
    let mut owners = std::collections::BTreeSet::new();
    for entry in entries {
        owners.insert(entry.owner);
        match entry.shape {
            MemberShape::Method => census.methods = census.methods.saturating_add(1),
            MemberShape::Function => census.functions = census.functions.saturating_add(1),
            MemberShape::Table => census.tables = census.tables.saturating_add(1),
            MemberShape::Scalar => census.scalars = census.scalars.saturating_add(1),
        }
        if entry.calls > 0 && entry.indexes > 0 {
            census.mixed = census.mixed.saturating_add(1);
        }
        if entry.evidence != "source" {
            census.without_source_evidence = census.without_source_evidence.saturating_add(1);
        }
        if entry.register.is_some() {
            census.registered = census.registered.saturating_add(1);
        }
    }
    census.owner_paths = owners.len();
    census
}
"#,
    );
    out
}

fn render_entry(entry: &DerivedMember) -> String {
    let shape = match entry.shape {
        MemberShape::Method => "MemberShape::Method",
        MemberShape::Function => "MemberShape::Function",
        MemberShape::Table => "MemberShape::Table",
        MemberShape::Scalar => "MemberShape::Scalar",
    };
    let register = match entry.register {
        Some(address) => format!("Some(0x{address:08x})"),
        None => "None".to_string(),
    };
    format!(
        "    MemberEntry {{ owner: {:?}, name: {:?}, shape: {shape}, evidence: {:?}, reads: {}, calls: {}, method_calls: {}, indexes: {}, values: {}, register: {register} }},\n",
        entry.owner,
        entry.name,
        entry.evidence,
        entry.reads,
        entry.calls,
        entry.method_calls,
        entry.indexes,
        entry.values
    )
}

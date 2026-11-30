// SPDX-License-Identifier: GPL-3.0-or-later
//! Generate `src/instance_surface_table.rs`: the members the corpus reaches on `X:new()` values.
//!
//! The derivation itself lives in the library (`sf_script::instance_scan`), so this example, the
//! table's corpus test and any other instrument run **one** flow: this file walks the
//! installation's PAK archives (through the `sf-io` dev-dependency), asks for the measured class
//! set, and formats the result as Rust.
//!
//! Run from `Rust/` (stdout is the generated file; the summary goes to stderr):
//!
//! ```text
//!     cargo run -q -p sf-script --example instance_surface_scan --release > crates\sf-script\src\instance_surface_table.rs
//! ```
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::uninlined_format_args
)]

mod common;

use sf_script::host::MemberShape;
use sf_script::instance_scan::{derive, measured_classes, DerivedInstance, InstanceScan};

fn main() {
    let install = common::install_root();
    if !install.is_dir() {
        eprintln!(
            "skip: install root {} is absent (set SPELLFORCE_INSTALL)",
            install.display()
        );
        std::process::exit(2);
    }
    let classes = measured_classes();
    let corpus = common::collect_chunks(&install);
    let scan = derive(&classes, &corpus.chunks);

    eprintln!("== instance-surface scan ==");
    eprintln!(
        "classes: {} table-shaped host globals with a measured `new`; {} have at least one \
         measured instance member",
        scan.classes, scan.classes_with_members
    );
    eprintln!(
        "instance members: {} ({} methods, {} functions, {} tables, {} values); {} distinct \
         spellings; {} mixed; {} written by a chunk and excluded",
        scan.entries.len(),
        scan.methods,
        scan.functions,
        scan.tables,
        scan.scalars,
        scan.names,
        scan.mixed,
        scan.written
    );
    eprintln!(
        "constructor calls: {} (bound to a local {}, used directly {}, stored in a global {}, \
         passed as an argument {}, returned {}, written into a table {}, dropped {})",
        scan.constructors,
        scan.local_bindings,
        scan.direct_chains,
        scan.escapes_global,
        scan.escapes_argument,
        scan.escapes_return,
        scan.escapes_table,
        scan.escapes_dropped
    );
    eprintln!(
        "dynamic instance indexes: {}; index bases the flow could not attribute: {}; members the \
         tolua register also carries: {}",
        scan.dynamic_indexes, scan.undecoded_bases, scan.registered
    );
    eprintln!(
        "compiled chunks: {} ({} undump failures)",
        corpus.chunks.len(),
        scan.load_failures
    );

    print!("{}", render(&scan, &classes));
}

fn render(scan: &InstanceScan, classes: &std::collections::BTreeSet<String>) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        r#"//! The members the shipped chunks reach on the values `X:new()` returns: as data.
//!
//! GENERATED FILE - do not hand-edit. Regenerate from `Rust/` with:
//!
//! ```text
//!     cargo run -q -p sf-script --example instance_surface_scan --release > crates\sf-script\src\instance_surface_table.rs
//! ```
//!
//! **What this is.** The member surface (`member_surface_table.rs`) stops at the class table:
//! `CGdsFigureAlive:new(...)` is a *member*, but the value it returns is not. This table is the
//! members the compiled chunks reach on that value, derived by `sf_script::instance_scan::derive`
//! from the same population: **{entries} members** of **{classes} class tables** (host tables
//! with a measured `new`), of which **{with_members}** have at least one measured instance member.
//!
//! **The instrument.** A bounded value-flow over the compiled chunks: a constructor call
//! (`OP_GETGLOBAL X; OP_PUSHSELF new; ...; OP_CALL`) produces an instance token, `OP_SETLOCAL`
//! binds it to a slot, and an index of the token by a constant name is a member of `X`'s
//! instances. The shape is a use fact: the instruction that consumes the member decides - a `:`
//! call (method), a dotted call (function), another index (table), or a plain value. The flow
//! propagates only along straight-line instruction runs; every jump starts a fresh segment, so a
//! token is never carried across a branch.
//!
//! **What it does not see, counted rather than guessed.** Of {constructors} recognised
//! constructor calls, {local_bindings} results were bound to a local slot and {direct_chains}
//! were indexed directly; the rest escape and are **not followed**: {escapes_global} stored in a
//! global, {escapes_argument} passed as an argument, {escapes_return} returned, {escapes_table}
//! written into a table, {escapes_dropped} consumed by an operation that does not carry them.
//! A key that is not a constant string ({dynamic} occurrences) has no spelling. That is why this
//! is a **lower bound** on the instance surface.
//!
//! **No member here was invented.** A spelling enters only because a compiled chunk's constant
//! table names it on a token that provably came from that class's `new`. A member a chunk writes
//! (`c.foo = ...`) is the script's field and is excluded ({written} such members). `register` is
//! the tolua register's class-method address when the register carries the same class and member
//! spelling ({registered} members); such a member reuses the register's decoded arity.
"#,
        entries = scan.entries.len(),
        classes = scan.classes,
        with_members = scan.classes_with_members,
        constructors = scan.constructors,
        local_bindings = scan.local_bindings,
        direct_chains = scan.direct_chains,
        escapes_global = scan.escapes_global,
        escapes_argument = scan.escapes_argument,
        escapes_return = scan.escapes_return,
        escapes_table = scan.escapes_table,
        escapes_dropped = scan.escapes_dropped,
        dynamic = scan.dynamic_indexes,
        written = scan.written,
        registered = scan.registered
    ));
    out.push('\n');
    out.push_str("use crate::host::MemberShape;\n\n");
    out.push_str("/// One member of a class's instances: how the flow uses it.\n");
    out.push_str("#[derive(Clone, Copy, Debug, PartialEq, Eq)]\n");
    out.push_str("pub struct InstanceEntry {\n");
    out.push_str("    /// The class table the instances came from.\n");
    out.push_str("    pub class: &'static str,\n");
    out.push_str("    /// The member's spelling, byte for byte as the chunk carries it.\n");
    out.push_str("    pub name: &'static str,\n");
    out.push_str("    /// The shape the flow's use of the member asks for.\n");
    out.push_str("    pub shape: MemberShape,\n");
    out.push_str("    /// Where the shape came from: `flow` for every entry.\n");
    out.push_str("    pub evidence: &'static str,\n");
    out.push_str("    /// Times an instance token was indexed by this name.\n");
    out.push_str("    pub reads: u32,\n");
    out.push_str("    /// Positions where the member is a call's callee.\n");
    out.push_str("    pub calls: u32,\n");
    out.push_str("    /// Of `calls`, the positions reached through `:`.\n");
    out.push_str("    pub method_calls: u32,\n");
    out.push_str("    /// Positions where the member is an index base.\n");
    out.push_str("    pub indexes: u32,\n");
    out.push_str("    /// Positions where the member is consumed as a value.\n");
    out.push_str("    pub values: u32,\n");
    out.push_str("    /// The tolua register's address when it carries this class and member.\n");
    out.push_str("    pub register: Option<u32>,\n");
    out.push_str("}\n\n");

    out.push_str(&format!(
        "/// Instance members of the class tables, at depth one.\npub const INSTANCE_ENTRIES: usize = {};\n",
        scan.entries.len()
    ));
    out.push_str(&format!(
        "/// Instance members reached through `:`.\npub const INSTANCE_METHODS: usize = {};\n",
        scan.methods
    ));
    out.push_str(&format!(
        "/// Instance members called through `.` or `[key]`.\npub const INSTANCE_FUNCTIONS: usize = {};\n",
        scan.functions
    ));
    out.push_str(&format!(
        "/// Instance members used as an index base.\npub const INSTANCE_TABLES: usize = {};\n",
        scan.tables
    ));
    out.push_str(&format!(
        "/// Instance members only read as a value.\npub const INSTANCE_SCALARS: usize = {};\n",
        scan.scalars
    ));
    out.push_str(&format!(
        "/// Class tables the scan rooted at (a host table with a measured `new`).\npub const INSTANCE_CLASS_COUNT: usize = {};\n",
        scan.classes
    ));
    out.push_str(&format!(
        "/// Classes with at least one measured instance member.\npub const INSTANCE_CLASSES_WITH_MEMBERS: usize = {};\n",
        scan.classes_with_members
    ));
    out.push_str(&format!(
        "/// Distinct member spellings across all classes.\npub const INSTANCE_NAMES: usize = {};\n",
        scan.names
    ));
    out.push_str(&format!(
        "/// Constructor calls the flow recognised.\npub const INSTANCE_CONSTRUCTORS: u32 = {};\n",
        scan.constructors
    ));
    out.push_str(&format!(
        "/// Constructor results bound to a local slot and followed.\npub const INSTANCE_LOCAL_BINDINGS: u32 = {};\n",
        scan.local_bindings
    ));
    out.push_str(&format!(
        "/// Constructor results indexed directly and followed.\npub const INSTANCE_DIRECT_CHAINS: u32 = {};\n",
        scan.direct_chains
    ));
    out.push_str(&format!(
        "/// Instance members used as a callee and as an index base.\npub const INSTANCE_MIXED: usize = {};\n",
        scan.mixed
    ));
    out.push_str(&format!(
        "/// Instance members a chunk writes: a script's field, excluded.\npub const INSTANCE_WRITTEN: usize = {};\n",
        scan.written
    ));
    out.push_str(&format!(
        "/// Instance members the tolua register carries as a class method.\npub const INSTANCE_REGISTERED: usize = {};\n",
        scan.registered
    ));
    out.push_str(&format!(
        "/// Index expressions on an instance whose key is not a string literal.\npub const INSTANCE_DYNAMIC_INDEXES: u32 = {};\n\n",
        scan.dynamic_indexes
    ));

    out.push_str(
        "/// The class spellings the corpus constructs, in name order.\n#[rustfmt::skip]\n",
    );
    out.push_str(&format!(
        "pub static INSTANCE_CLASSES: [&str; {}] = [\n",
        classes.len()
    ));
    for class in classes {
        out.push_str(&format!("    {:?},\n", class));
    }
    out.push_str("];\n\n");

    out.push_str("/// Every measured instance member, in (class, name) order.\n#[rustfmt::skip]\n");
    out.push_str(&format!(
        "pub static INSTANCE_SURFACE: [InstanceEntry; {}] = [\n",
        scan.entries.len()
    ));
    for entry in &scan.entries {
        out.push_str(&render_entry(entry));
    }
    out.push_str("];\n");

    out.push_str(
        r#"
/// The members of one class's instances, a contiguous run of the sorted table.
pub fn members_of(class: &str) -> &'static [InstanceEntry] {
    let start = INSTANCE_SURFACE.partition_point(|entry| entry.class < class);
    let end = INSTANCE_SURFACE.partition_point(|entry| entry.class <= class);
    INSTANCE_SURFACE.get(start..end).unwrap_or(&[])
}

/// The entry for one instance member, if the flow carries it.
pub fn find_member(class: &str, name: &str) -> Option<&'static InstanceEntry> {
    members_of(class)
        .iter()
        .find(|entry| entry.name.as_bytes() == name.as_bytes())
}

/// Whether the corpus constructs instances of `class`: a host table with a measured `new`.
pub fn is_class(class: &str) -> bool {
    INSTANCE_CLASSES
        .binary_search_by(|candidate| candidate.as_bytes().cmp(class.as_bytes()))
        .is_ok()
}

/// What a set of instance entries contains, counted from a slice rather than from this file's
/// constants, so a test can count a seeded set and watch the numbers move (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstanceCensus {
    pub members: usize,
    pub methods: usize,
    pub functions: usize,
    pub tables: usize,
    pub scalars: usize,
    pub classes: usize,
    pub mixed: usize,
    pub registered: usize,
}

/// Count the entries in `entries`.
pub fn census(entries: &[InstanceEntry]) -> InstanceCensus {
    let mut census = InstanceCensus {
        members: entries.len(),
        methods: 0,
        functions: 0,
        tables: 0,
        scalars: 0,
        classes: 0,
        mixed: 0,
        registered: 0,
    };
    let mut classes = std::collections::BTreeSet::new();
    for entry in entries {
        classes.insert(entry.class);
        match entry.shape {
            MemberShape::Method => census.methods = census.methods.saturating_add(1),
            MemberShape::Function => census.functions = census.functions.saturating_add(1),
            MemberShape::Table => census.tables = census.tables.saturating_add(1),
            MemberShape::Scalar => census.scalars = census.scalars.saturating_add(1),
        }
        if entry.calls > 0 && entry.indexes > 0 {
            census.mixed = census.mixed.saturating_add(1);
        }
        if entry.register.is_some() {
            census.registered = census.registered.saturating_add(1);
        }
    }
    census.classes = classes.len();
    census
}
"#,
    );
    out
}

fn render_entry(entry: &DerivedInstance) -> String {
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
        "    InstanceEntry {{ class: {:?}, name: {:?}, shape: {shape}, evidence: {:?}, reads: {}, calls: {}, method_calls: {}, indexes: {}, values: {}, register: {register} }},\n",
        entry.class,
        entry.name,
        entry.evidence,
        entry.reads,
        entry.calls,
        entry.method_calls,
        entry.indexes,
        entry.values
    )
}

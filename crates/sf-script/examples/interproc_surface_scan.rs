// SPDX-License-Identifier: GPL-3.0-or-later
//! Generate `src/interproc_surface_table.rs`: the instance members the **interprocedural** flow
//! reaches - a constructor result carried across a `return` or an argument.
//!
//! The derivation lives in the library (`sf_script::interproc_scan`), so this example, the
//! table's corpus test and any other instrument run **one** flow. This file walks the
//! installation's PAK archives (through the `sf-io` dev-dependency), asks for the measured class
//! set, and formats the result as Rust.
//!
//! Run from `Rust/` (stdout is the generated file; the summary goes to stderr):
//!
//! ```text
//!     cargo run -q -p sf-script --example interproc_surface_scan --release > crates\sf-script\src\interproc_surface_table.rs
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
use sf_script::instance_scan::measured_classes;
use sf_script::interproc_scan::{derive, DerivedInterproc, InterprocScan};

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

    eprintln!("== interprocedural instance-surface scan ==");
    eprintln!(
        "classes: {} table-shaped host globals with a measured `new`; {} have at least one \
         interprocedural member",
        scan.classes, scan.classes_with_members
    );
    eprintln!(
        "members: {} ({} methods, {} functions, {} tables, {} values); {} distinct spellings; \
         {} mixed; {} written by a chunk and excluded; {} also measured by the local flow",
        scan.entries.len(),
        scan.methods,
        scan.functions,
        scan.tables,
        scan.scalars,
        scan.names,
        scan.mixed,
        scan.written,
        scan.local_overlap
    );
    eprintln!(
        "uses: {} carried by a return, {} by a parameter, {} by a global; {} constructors ({} local, \
         {} direct, {} dynamic key)",
        scan.uses_via_return,
        scan.uses_via_parameter,
        scan.uses_via_global,
        scan.constructors,
        scan.local_bindings,
        scan.direct_chains,
        scan.dynamic_indexes
    );
    eprintln!(
        "call graph: {} resolved global functions, {} ambiguous global names, {} resolved calls, \
         {} ambiguous calls; {} functions return a class, {} classes returned; {} parameter slots \
         ({} unique, {} ambiguous); {} ambiguous index uses refused, {} unresolved parameter index \
         uses",
        scan.global_functions,
        scan.ambiguous_globals,
        scan.calls_resolved,
        scan.ambiguous_calls,
        scan.functions_with_returns,
        scan.returned_classes,
        scan.parameter_slots,
        scan.parameter_slots_unique,
        scan.parameter_slots_ambiguous,
        scan.ambiguous_indexes,
        scan.unresolved_parameter_indexes
    );
    eprintln!(
        "boundary tokens: {} call results carried a class from a return, {} parameter uses resolved \
         to one class",
        scan.return_tokens, scan.parameter_tokens
    );
    eprintln!(
        "returned instances went: {} indexed (named), {} passed to an unresolved callee, {} into a \
         table, {} into a global, {} returned again, {} dropped",
        scan.return_indexed,
        scan.return_passed,
        scan.return_tabled,
        scan.return_global,
        scan.return_returned,
        scan.return_dropped
    );
    eprintln!("return summaries:");
    for summary in &scan.return_summaries {
        eprintln!("    {} -> {:?}", summary.function, summary.classes);
    }
    eprintln!("return edges actually followed (top 20):");
    for (function, count) in &scan.return_targets {
        eprintln!("    {count:>6}  {function}");
    }
    eprintln!("globals assigned once from a constructor result:");
    for (name, classes) in &scan.global_instance_names {
        eprintln!("    {name} -> {classes:?}");
    }
    eprintln!(
        "fixed point: {} rounds; round cap reached: {}",
        scan.rounds, scan.refused_round_cap
    );
    eprintln!(
        "corroboration: {} of {} entries have an independent signal ({} the class table's own \
         member, {} the register's same class+member, {} the register's spelling somewhere)",
        scan.corroborated,
        scan.entries.len(),
        scan.corroborated_by_class_member,
        scan.corroborated_by_register,
        scan.corroborated_by_register_spelling
    );
    eprintln!(
        "compiled chunks: {} ({} undump failures)",
        corpus.chunks.len(),
        scan.load_failures
    );
    eprintln!("-- entries --");
    for entry in &scan.entries {
        eprintln!(
            "  {:38} {:32} {:8} reads {:>3} (return {} / parameter {}){}",
            entry.entry.class,
            entry.entry.name,
            entry.entry.evidence,
            entry.entry.reads,
            entry.via_return,
            entry.via_parameter,
            if entry.corroborated() {
                "  [corroborated]"
            } else {
                ""
            }
        );
    }

    print!("{}", render(&scan));
}

fn render(scan: &InterprocScan) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        r#"//! The instance members the shipped chunks reach across a **function boundary**: as data.
//!
//! GENERATED FILE - do not hand-edit. Regenerate from `Rust/` with:
//!
//! ```text
//!     cargo run -q -p sf-script --example interproc_surface_scan --release > crates\sf-script\src\interproc_surface_table.rs
//! ```
//!
//! **What this is.** `instance_surface_table.rs` is the **local** flow: a constructor result the
//! same straight-line run keeps in a slot or indexes directly. This table is the **interprocedural**
//! layer: the members the corpus calls on a `new` result the local flow could not follow because
//! it left through a `return`, an argument, or a global. It is **{entries} {entry_word}** of
//! **{classes} class tables** (the same measured classes), of which **{with_members}** have a
//! member here. No entry repeats a local entry: **{overlap}** uses the local flow already carries
//! are excluded, so a census can attribute a difference to this layer alone.
//!
//! **The instrument.** A monotone fixed point over the corpus's call graph: a function's **return
//! summary** is the set of classes whose `new` result it can hand back, and a call site turns that
//! summary into an instance token which its own local flow follows. Symmetrically, each call site
//! contributes its argument classes to the callee's **parameter slots**, and a global the corpus
//! assigns exactly once (or that one straight run writes and reads) carries its class to the read.
//! Callees are resolved through a closure this instruction creates (`OP_CLOSURE`) or a global the
//! corpus assigns exactly once; a name with more than one write is refused
//! ({ambiguous_globals} names). The iteration took {rounds} rounds on this corpus (the bound is
//! {max_rounds}); a run that hits the bound says so.
//!
//! **Precision: a name is placed on one class or not at all.** A value that may be one of several
//! classes is a `Candidates` token; a use on it is **refused** ({ambiguous_indexes} index uses,
//! {ambiguous_calls} calls through an ambiguous global). Every entry below is a use on a single
//! provable class: {via_return} uses crossed a `return`, {via_parameter} an argument,
//! {via_global} a global.
//!
//! **Corroboration.** {corroborated} of {entries} entries have an independent signal: {by_class}
//! are a member of the same class in `member_surface_table` (the class table itself), {by_register}
//! are the register's **same class and member** (such an entry also reuses the register's decoded
//! arity), and {by_spelling} have their **spelling** attested by the register somewhere (a free
//! function or a method of another class). The last signal attests the name, not the placement,
//! and is counted apart.
//!
//! **What it cannot see, stated not guessed.** A value stored in a table keyed by a runtime value,
//! a value written into a table constructor, a value that crosses a coroutine, a method called
//! through a variable, and a function stored in a table field are **not** followed. {unresolved}
//! index uses were on a parameter no call site was seen to fill. That is why this remains a
//! **lower bound**.
"#,
        entries = scan.entries.len(),
        classes = scan.classes,
        with_members = scan.classes_with_members,
        entry_word = if scan.entries.len() == 1 { "member" } else { "members" },
        overlap = scan.local_overlap,
        ambiguous_globals = scan.ambiguous_globals,
        rounds = scan.rounds,
        max_rounds = sf_script::interproc_scan::MAX_INTERPROC_ROUNDS,
        ambiguous_indexes = scan.ambiguous_indexes,
        ambiguous_calls = scan.ambiguous_calls,
        via_return = scan.uses_via_return,
        via_parameter = scan.uses_via_parameter,
        via_global = scan.uses_via_global,
        corroborated = scan.corroborated,
        by_class = scan.corroborated_by_class_member,
        by_register = scan.corroborated_by_register,
        by_spelling = scan.corroborated_by_register_spelling,
        unresolved = scan.unresolved_parameter_indexes
    ));
    out.push('\n');
    out.push_str("use crate::host::MemberShape;\n");
    out.push_str("use crate::instance_surface_table::InstanceEntry;\n\n");

    out.push_str(&format!(
        "/// Interprocedural instance members of the class tables.\npub const INTERPROC_ENTRIES: usize = {};\n",
        scan.entries.len()
    ));
    out.push_str(&format!(
        "/// Interprocedural members reached through `:`.\npub const INTERPROC_METHODS: usize = {};\n",
        scan.methods
    ));
    out.push_str(&format!(
        "/// Interprocedural members called through `.` or `[key]`.\npub const INTERPROC_FUNCTIONS: usize = {};\n",
        scan.functions
    ));
    out.push_str(&format!(
        "/// Interprocedural members used as an index base.\npub const INTERPROC_TABLES: usize = {};\n",
        scan.tables
    ));
    out.push_str(&format!(
        "/// Interprocedural members only read as a value.\npub const INTERPROC_SCALARS: usize = {};\n",
        scan.scalars
    ));
    out.push_str(&format!(
        "/// Classes with at least one interprocedural member.\npub const INTERPROC_CLASSES_WITH_MEMBERS: usize = {};\n",
        scan.classes_with_members
    ));
    out.push_str(&format!(
        "/// Distinct interprocedural member spellings.\npub const INTERPROC_NAMES: usize = {};\n",
        scan.names
    ));
    out.push_str(&format!(
        "/// Entries whose uses crossed a `return`.\npub const INTERPROC_VIA_RETURN: usize = {};\n",
        scan.entries.iter().filter(|e| e.via_return > 0).count()
    ));
    out.push_str(&format!(
        "/// Entries whose uses crossed an argument.\npub const INTERPROC_VIA_PARAMETER: usize = {};\n",
        scan.entries.iter().filter(|e| e.via_parameter > 0).count()
    ));
    out.push_str(&format!(
        "/// Entries whose uses crossed a global.\npub const INTERPROC_VIA_GLOBAL: usize = {};\n",
        scan.entries.iter().filter(|e| e.via_global > 0).count()
    ));
    out.push_str(&format!(
        "/// Entries with an independent corroborating signal.\npub const INTERPROC_CORROBORATED: usize = {};\n",
        scan.corroborated
    ));
    out.push_str(&format!(
        "/// Of those, entries the class table carries as its own member.\npub const INTERPROC_CORROBORATED_BY_CLASS_MEMBER: usize = {};\n",
        scan.corroborated_by_class_member
    ));
    out.push_str(&format!(
        "/// Of those, entries the tolua register also carries.\npub const INTERPROC_CORROBORATED_BY_REGISTER: usize = {};\n",
        scan.corroborated_by_register
    ));
    out.push_str(&format!(
        "/// Of those, entries whose spelling the tolua register carries somewhere.\npub const INTERPROC_CORROBORATED_BY_REGISTER_SPELLING: usize = {};\n",
        scan.corroborated_by_register_spelling
    ));
    out.push_str(&format!(
        "/// Uses the local flow already carried and this table does not repeat.\npub const INTERPROC_LOCAL_OVERLAP: usize = {};\n\n",
        scan.local_overlap
    ));

    out.push_str("/// Every interprocedural member, in (class, name) order.\n#[rustfmt::skip]\n");
    out.push_str(&format!(
        "pub static INTERPROC_SURFACE: [InstanceEntry; {}] = [\n",
        scan.entries.len()
    ));
    for entry in &scan.entries {
        out.push_str(&render_entry(entry));
    }
    out.push_str("];\n");

    out.push_str(
        r#"
/// The interprocedural members of one class's instances, a contiguous run of the sorted table.
pub fn members_of(class: &str) -> &'static [InstanceEntry] {
    let start = INTERPROC_SURFACE.partition_point(|entry| entry.class < class);
    let end = INTERPROC_SURFACE.partition_point(|entry| entry.class <= class);
    INTERPROC_SURFACE.get(start..end).unwrap_or(&[])
}

/// The entry for one interprocedural member, if this layer carries it.
pub fn find_member(class: &str, name: &str) -> Option<&'static InstanceEntry> {
    members_of(class)
        .iter()
        .find(|entry| entry.name.as_bytes() == name.as_bytes())
}
"#,
    );
    out
}

fn render_entry(entry: &DerivedInterproc) -> String {
    let shape = match entry.entry.shape {
        MemberShape::Method => "MemberShape::Method",
        MemberShape::Function => "MemberShape::Function",
        MemberShape::Table => "MemberShape::Table",
        MemberShape::Scalar => "MemberShape::Scalar",
    };
    let register = match entry.entry.register {
        Some(address) => format!("Some(0x{address:08x})"),
        None => "None".to_string(),
    };
    format!(
        "    InstanceEntry {{ class: {:?}, name: {:?}, shape: {shape}, evidence: {:?}, reads: {}, calls: {}, method_calls: {}, indexes: {}, values: {}, register: {register} }},\n",
        entry.entry.class,
        entry.entry.name,
        entry.entry.evidence,
        entry.entry.reads,
        entry.entry.calls,
        entry.entry.method_calls,
        entry.entry.indexes,
        entry.entry.values
    )
}

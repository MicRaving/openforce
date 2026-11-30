// SPDX-License-Identifier: GPL-3.0-or-later
//! Generate `src/table_surface_table.rs`: the instance members the corpus reaches through a
//! **constant-keyed table** - an instance stored at a literal key and the member used on what
//! that key reads back.
//!
//! The derivation lives in the library (`sf_script::interproc_scan`), so this example, the
//! table's corpus test and the census run **one** flow. This file walks the installation's PAK
//! archives (through the `sf-io` dev-dependency), asks for the measured class set, and formats
//! the result as Rust. It prints the full composition to stderr, including why a read did not
//! resolve.
//!
//! Run from `Rust/` (stdout is the generated file; the summary goes to stderr):
//!
//! ```text
//!     cargo run -q -p sf-script --example table_surface_scan --release > $env:TEMP\table_surface_table.rs
//!     Copy-Item $env:TEMP\table_surface_table.rs crates\sf-script\src\table_surface_table.rs -Force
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
use sf_script::interproc_scan::{derive, DerivedTable, InterprocScan};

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

    eprintln!("== constant-keyed table surface scan ==");
    eprintln!(
        "classes: {} table-shaped host globals with a measured `new`; {} have a member through a \
         constant-keyed table",
        scan.classes, scan.table_classes_with_members
    );
    eprintln!(
        "members: {} ({} methods, {} functions, {} tables, {} values); {} distinct spellings; \
         {} mixed; {} written by a chunk and excluded; {} already in the local layer, {} already \
         in the interprocedural layer",
        scan.table_count,
        scan.table_methods,
        scan.table_functions,
        scan.table_tables,
        scan.table_scalars,
        scan.table_names,
        scan.table_mixed,
        scan.table_written,
        scan.table_local_overlap,
        scan.table_interproc_overlap
    );
    eprintln!(
        "uses: {} carried by a table created in the same straight run, {} by a global table the \
         corpus creates once",
        scan.table_uses_run, scan.table_uses_named
    );
    eprintln!(
        "tables: {} constructors; {} globals created exactly once from a table constructor; \
         literal-key instance stores {} (SETTABLE {}, SETLIST {}, SETMAP {}); non-instance stores \
         at a literal key {}; nested table stores (not followed) {}; runtime-key stores (not \
         followed) {}",
        scan.tables_created,
        scan.named_tables,
        scan.run_table_stores
            .saturating_add(scan.named_table_stores),
        scan.table_stores_settable,
        scan.table_stores_setlist,
        scan.table_stores_setmap,
        scan.table_non_instance_stores,
        scan.nested_table_stores,
        scan.table_dynamic_stores
    );
    eprintln!(
        "table values leaving the flow: {} passed to a callee (arguments, including a method's \
         receiver), {} returned, {} stored in a global",
        scan.tables_passed, scan.tables_returned, scan.tables_globalled
    );
    eprintln!(
        "reads: {} by a literal key ({} run, {} named); empty key {}, unstable key {} (a store \
         leaves a non-instance there), ambiguous key {}; runtime-key reads (not followed) {}",
        scan.table_reads,
        scan.table_reads_run,
        scan.table_reads_named,
        scan.table_reads_empty,
        scan.table_reads_unstable,
        scan.table_reads_ambiguous,
        scan.table_dynamic_keys
    );
    eprintln!(
        "fixed point: {} rounds (table shapes join the interprocedural one); round cap reached: {}",
        scan.rounds, scan.refused_round_cap
    );
    eprintln!(
        "corroboration: {} of {} entries have an independent signal ({} the class table's own \
         member, {} the register's same class+member, {} the register's spelling somewhere)",
        scan.table_corroborated,
        scan.table_count,
        scan.table_corroborated_by_class_member,
        scan.table_corroborated_by_register,
        scan.table_corroborated_by_register_spelling
    );
    eprintln!(
        "compiled chunks: {} ({} undump failures)",
        corpus.chunks.len(),
        scan.load_failures
    );
    eprintln!(
        "-- read notes (bounded at {}; the counters carry the population) --",
        sf_script::interproc_scan::MAX_TABLE_READ_NOTES
    );
    for (label, key, outcome) in &scan.table_read_notes {
        eprintln!("  {outcome:9} {key:30} {label}");
    }
    eprintln!("-- entries --");
    for entry in &scan.table_entries {
        eprintln!(
            "  {:38} {:32} {:16} reads {:>3} (run {} / named {}){}",
            entry.entry.class,
            entry.entry.name,
            entry.entry.evidence,
            entry.entry.reads,
            entry.via_run,
            entry.via_named,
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
        r#"//! The instance members the shipped chunks reach through a **constant-keyed table**: as data.
//!
//! GENERATED FILE - do not hand-edit. Regenerate from `Rust/` with:
//!
//! ```text
//!     cargo run -q -p sf-script --example table_surface_scan --release > $env:TEMP\table_surface_table.rs
//!     Copy-Item $env:TEMP\table_surface_table.rs crates\sf-script\src\table_surface_table.rs -Force
//! ```
//!
//! **What this is.** A table gets a **shape** when an instance is stored at a **literal** key
//! (`t.k = X:new()`, `t[1] = X:new()`, or a constructor `{{k = X:new()}}` / `{{X:new(), ...}}`),
//! and the shape is read back at that same key (`t.k:Foo()`). A table is followed by identity
//! either inside the straight run that created it, or through a global the corpus creates
//! **exactly once** from a table constructor. This table is **{entries} {entry_word}** of
//! **{classes} class tables**, of which **{with_members}** have a member here. It repeats no
//! local or interprocedural entry ({local_overlap} and {interproc_overlap} were excluded), so a
//! census can attribute a difference to this layer alone.
//!
//! **The instrument, in one paragraph.** One bounded value-flow over the 10,518 compiled chunks.
//! Slots are explicit (`OP_GETLOCAL` / `OP_SETLOCAL`); the flow is straight-line only, so a
//! binding never crosses a jump. A table value carries an identity: a `Run` id for a table the
//! same run creates, a `Named` global when the corpus writes the name exactly once and that
//! write is a table constructor. `OP_SETTABLE` / `OP_SETLIST` / `OP_SETMAP` store into the
//! shape at a literal string or integer key; `OP_GETDOTTED` / `OP_GETTABLE` / `OP_GETINDEXED`
//! read it back. **Last write wins inside one run** (the run has one order); a **named** table's
//! corpus-wide shape is a monotone map merged across a fixed point of **{rounds} rounds**
//! (bound {max_rounds}, cap reached: {cap}). Every store whose value is not provably an
//! instance of one class **poisons** the key, so a read there is refused rather than guessed:
//! {non_instance} such stores, {unstable} refused reads. Two classes at one key are refused too
//! ({ambiguous} reads).
//!
//! **What the corpus does, measured.** Instances reach literal keys **{stores}** times, of which
//! **{setlist}** are list-constructor positions (`{{X:new(), ...}}`), **{setmap}** are
//! named-field constructor positions, and **{settable}** are field assignments (`t.k = ...`).
//! **{dynamic}** stores use a key the flow cannot name. The tables then leave the flow:
//! **{passed}** table values are handed to a callee (including a method receiver), **{returned}**
//! returned, **{globalled}** stored in a global. Only **{reads}** literal-key reads come back
//! ({run_reads} run-local, {named_reads} named); {empty} hit a key with no instance, {unstable}
//! a key with a non-instance store, {ambiguous} several classes. That composition is why this
//! table is **{entries}**: the corpus's instance tables are *iterated* or *passed*, not read
//! back at a literal key this flow can name. A runtime-keyed table, an iterated table, a table
//! passed across a call and a table returned by a function are **out of reach and stated as
//! such** - not guessed.
//!
//! **Corroboration.** {corroborated} of {entries} entries have an independent signal: {by_class}
//! are a member of the same class in `member_surface_table`, {by_register} are the register's
//! same class and member, and {by_spelling} have their spelling attested by the register
//! somewhere (a free function or a method of another class; the name, not the placement).
//!
//! **A named table's read is not order-proved.** The write and the read can be in different
//! chunks, so the instrument proves *which class the corpus can put at that key*, not that the
//! read happens after the write. The run-local kind has no such caveat: on one path the write
//! precedes the read.
//!
//! **A stub is not a binding.** An entry here is a measured *name*, not engine behaviour.
//!"#,
        entries = scan.table_count,
        entry_word = if scan.table_count == 1 { "member" } else { "members" },
        classes = scan.classes,
        with_members = scan.table_classes_with_members,
        local_overlap = scan.table_local_overlap,
        interproc_overlap = scan.table_interproc_overlap,
        rounds = scan.rounds,
        max_rounds = sf_script::interproc_scan::MAX_INTERPROC_ROUNDS,
        cap = scan.refused_round_cap,
        non_instance = scan.table_non_instance_stores,
        unstable = scan.table_reads_unstable,
        ambiguous = scan.table_reads_ambiguous,
        stores = scan.run_table_stores.saturating_add(scan.named_table_stores),
        setlist = scan.table_stores_setlist,
        setmap = scan.table_stores_setmap,
        settable = scan.table_stores_settable,
        dynamic = scan.table_dynamic_stores,
        passed = scan.tables_passed,
        returned = scan.tables_returned,
        globalled = scan.tables_globalled,
        reads = scan.table_reads,
        run_reads = scan.table_reads_run,
        named_reads = scan.table_reads_named,
        empty = scan.table_reads_empty,
        corroborated = scan.table_corroborated,
        by_class = scan.table_corroborated_by_class_member,
        by_register = scan.table_corroborated_by_register,
        by_spelling = scan.table_corroborated_by_register_spelling
    ));
    out.push('\n');
    out.push_str("#[allow(unused_imports)]\nuse crate::host::MemberShape;\n");
    out.push_str("use crate::instance_surface_table::InstanceEntry;\n\n");

    out.push_str(&format!(
        "/// Members reached through a constant-keyed table.\npub const TABLE_ENTRIES: usize = {};\n",
        scan.table_count
    ));
    out.push_str(&format!(
        "/// Table members reached through `:`.\npub const TABLE_METHODS: usize = {};\n",
        scan.table_methods
    ));
    out.push_str(&format!(
        "/// Table members called through `.` or `[key]`.\npub const TABLE_FUNCTIONS: usize = {};\n",
        scan.table_functions
    ));
    out.push_str(&format!(
        "/// Table members used as an index base.\npub const TABLE_TABLES: usize = {};\n",
        scan.table_tables
    ));
    out.push_str(&format!(
        "/// Table members only read as a value.\npub const TABLE_SCALARS: usize = {};\n",
        scan.table_scalars
    ));
    out.push_str(&format!(
        "/// Classes with at least one table member.\npub const TABLE_CLASSES_WITH_MEMBERS: usize = {};\n",
        scan.table_classes_with_members
    ));
    out.push_str(&format!(
        "/// Distinct table member spellings.\npub const TABLE_NAMES: usize = {};\n",
        scan.table_names
    ));
    out.push_str(&format!(
        "/// Entries whose uses crossed a table created in the same run.\npub const TABLE_VIA_RUN: usize = {};\n",
        scan.table_entries.iter().filter(|entry| entry.via_run > 0).count()
    ));
    out.push_str(&format!(
        "/// Entries whose uses crossed a named table.\npub const TABLE_VIA_NAMED: usize = {};\n",
        scan.table_entries
            .iter()
            .filter(|entry| entry.via_named > 0)
            .count()
    ));
    out.push_str(&format!(
        "/// Entries with an independent corroborating signal.\npub const TABLE_CORROBORATED: usize = {};\n",
        scan.table_corroborated
    ));
    out.push_str(&format!(
        "/// Of those, entries the class table carries as its own member.\npub const TABLE_CORROBORATED_BY_CLASS_MEMBER: usize = {};\n",
        scan.table_corroborated_by_class_member
    ));
    out.push_str(&format!(
        "/// Of those, entries the register also carries as the same class and member.\npub const TABLE_CORROBORATED_BY_REGISTER: usize = {};\n",
        scan.table_corroborated_by_register
    ));
    out.push_str(&format!(
        "/// Of those, entries whose spelling the register carries somewhere.\npub const TABLE_CORROBORATED_BY_REGISTER_SPELLING: usize = {};\n",
        scan.table_corroborated_by_register_spelling
    ));
    out.push_str(&format!(
        "/// Uses the local layer already carried and this table does not repeat.\npub const TABLE_LOCAL_OVERLAP: usize = {};\n",
        scan.table_local_overlap
    ));
    out.push_str(&format!(
        "/// Uses the interprocedural layer already carried and this table does not repeat.\npub const TABLE_INTERPROC_OVERLAP: usize = {};\n\n",
        scan.table_interproc_overlap
    ));
    out.push_str(&format!(
        "/// Table constructors the flow created.\npub const TABLE_CONSTRUCTORS: u32 = {};\n",
        scan.tables_created
    ));
    out.push_str(&format!(
        "/// Globals the corpus creates exactly once from a table constructor.\npub const TABLE_NAMED_GLOBALS: usize = {};\n",
        scan.named_tables
    ));
    out.push_str(&format!(
        "/// Literal-key instance stores into a table the flow follows.\npub const TABLE_LITERAL_STORES: u32 = {};\n",
        scan.run_table_stores.saturating_add(scan.named_table_stores)
    ));
    out.push_str(&format!(
        "/// Of those, field assignments (`t.k = X:new()`).\npub const TABLE_FIELD_STORES: u32 = {};\n",
        scan.table_stores_settable
    ));
    out.push_str(&format!(
        "/// Of those, list-constructor positions (`{{X:new(), ...}}`).\npub const TABLE_LIST_STORES: u32 = {};\n",
        scan.table_stores_setlist
    ));
    out.push_str(&format!(
        "/// Of those, named-field constructor positions (`{{k = X:new()}}`).\npub const TABLE_MAP_STORES: u32 = {};\n",
        scan.table_stores_setmap
    ));
    out.push_str(&format!(
        "/// Stores into a followed table by a runtime key: not followed.\npub const TABLE_DYNAMIC_STORES: u32 = {};\n",
        scan.table_dynamic_stores
    ));
    out.push_str(&format!(
        "/// Reads of a followed table by a literal key.\npub const TABLE_LITERAL_READS: u32 = {};\n",
        scan.table_reads
    ));
    out.push_str(&format!(
        "/// Of those, reads of a key no instance was stored at.\npub const TABLE_EMPTY_READS: u32 = {};\n",
        scan.table_reads_empty
    ));
    out.push_str(&format!(
        "/// Of those, reads of a key a non-instance store leaves unstable.\npub const TABLE_UNSTABLE_READS: u32 = {};\n",
        scan.table_reads_unstable
    ));
    out.push_str(&format!(
        "/// Of those, reads of a key several classes reach.\npub const TABLE_AMBIGUOUS_READS: u32 = {};\n\n",
        scan.table_reads_ambiguous
    ));

    out.push_str("/// Every table member, in (class, name) order.\n#[rustfmt::skip]\n");
    out.push_str(&format!(
        "pub static TABLE_SURFACE: [InstanceEntry; {}] = [\n",
        scan.table_count
    ));
    for entry in &scan.table_entries {
        out.push_str(&render_entry(entry));
    }
    out.push_str("];\n");

    out.push_str(
        r#"
/// The table members of one class's instances, a contiguous run of the sorted table.
pub fn members_of(class: &str) -> &'static [InstanceEntry] {
    let start = TABLE_SURFACE.partition_point(|entry| entry.class < class);
    let end = TABLE_SURFACE.partition_point(|entry| entry.class <= class);
    TABLE_SURFACE.get(start..end).unwrap_or(&[])
}

/// The entry for one table member, if this layer carries it.
pub fn find_member(class: &str, name: &str) -> Option<&'static InstanceEntry> {
    members_of(class)
        .iter()
        .find(|entry| entry.name.as_bytes() == name.as_bytes())
}
"#,
    );
    out
}

fn render_entry(entry: &DerivedTable) -> String {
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

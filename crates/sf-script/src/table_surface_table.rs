// SPDX-License-Identifier: GPL-3.0-or-later
//! The instance members the shipped chunks reach through a **constant-keyed table**: as data.
//!
//! GENERATED FILE - do not hand-edit. Regenerate from `Rust/` with:
//!
//! ```text
//!     cargo run -q -p sf-script --example table_surface_scan --release > $env:TEMP\table_surface_table.rs
//!     Copy-Item $env:TEMP\table_surface_table.rs crates\sf-script\src\table_surface_table.rs -Force
//! ```
//!
//! **What this is.** A table gets a **shape** when an instance is stored at a **literal** key
//! (`t.k = X:new()`, `t[1] = X:new()`, or a constructor `{k = X:new()}` / `{X:new(), ...}`),
//! and the shape is read back at that same key (`t.k:Foo()`). A table is followed by identity
//! either inside the straight run that created it, or through a global the corpus creates
//! **exactly once** from a table constructor. This table is **0 members** of
//! **111 class tables**, of which **0** have a member here. It repeats no
//! local or interprocedural entry (0 and 0 were excluded), so a
//! census can attribute a difference to this layer alone.
//!
//! **The instrument, in one paragraph.** One bounded value-flow over the 10,518 compiled chunks.
//! Slots are explicit (`OP_GETLOCAL` / `OP_SETLOCAL`); the flow is straight-line only, so a
//! binding never crosses a jump. A table value carries an identity: a `Run` id for a table the
//! same run creates, a `Named` global when the corpus writes the name exactly once and that
//! write is a table constructor. `OP_SETTABLE` / `OP_SETLIST` / `OP_SETMAP` store into the
//! shape at a literal string or integer key; `OP_GETDOTTED` / `OP_GETTABLE` / `OP_GETINDEXED`
//! read it back. **Last write wins inside one run** (the run has one order); a **named** table's
//! corpus-wide shape is a monotone map merged across a fixed point of **5 rounds**
//! (bound 8, cap reached: false). Every store whose value is not provably an
//! instance of one class **poisons** the key, so a read there is refused rather than guessed:
//! 1259902 such stores, 193 refused reads. Two classes at one key are refused too
//! (0 reads).
//!
//! **What the corpus does, measured.** Instances reach literal keys **180574** times, of which
//! **180510** are list-constructor positions (`{X:new(), ...}`), **64** are
//! named-field constructor positions, and **0** are field assignments (`t.k = ...`).
//! **14683** stores use a key the flow cannot name. The tables then leave the flow:
//! **503083** table values are handed to a callee (including a method receiver), **30**
//! returned, **1160** stored in a global. Only **1069** literal-key reads come back
//! (179 run-local, 890 named); 876 hit a key with no instance, 193
//! a key with a non-instance store, 0 several classes. That composition is why this
//! table is **0**: the corpus's instance tables are *iterated* or *passed*, not read
//! back at a literal key this flow can name. A runtime-keyed table, an iterated table, a table
//! passed across a call and a table returned by a function are **out of reach and stated as
//! such** - not guessed.
//!
//! **Corroboration.** 0 of 0 entries have an independent signal: 0
//! are a member of the same class in `member_surface_table`, 0 are the register's
//! same class and member, and 0 have their spelling attested by the register
//! somewhere (a free function or a method of another class; the name, not the placement).
//!
//! **A named table's read is not order-proved.** The write and the read can be in different
//! chunks, so the instrument proves *which class the corpus can put at that key*, not that the
//! read happens after the write. The run-local kind has no such caveat: on one path the write
//! precedes the read.
//!
//! **A stub is not a binding.** An entry here is a measured *name*, not engine behaviour.
//!
#[allow(unused_imports)]
use crate::host::MemberShape;
use crate::instance_surface_table::InstanceEntry;

/// Members reached through a constant-keyed table.
pub const TABLE_ENTRIES: usize = 0;
/// Table members reached through `:`.
pub const TABLE_METHODS: usize = 0;
/// Table members called through `.` or `[key]`.
pub const TABLE_FUNCTIONS: usize = 0;
/// Table members used as an index base.
pub const TABLE_TABLES: usize = 0;
/// Table members only read as a value.
pub const TABLE_SCALARS: usize = 0;
/// Classes with at least one table member.
pub const TABLE_CLASSES_WITH_MEMBERS: usize = 0;
/// Distinct table member spellings.
pub const TABLE_NAMES: usize = 0;
/// Entries whose uses crossed a table created in the same run.
pub const TABLE_VIA_RUN: usize = 0;
/// Entries whose uses crossed a named table.
pub const TABLE_VIA_NAMED: usize = 0;
/// Entries with an independent corroborating signal.
pub const TABLE_CORROBORATED: usize = 0;
/// Of those, entries the class table carries as its own member.
pub const TABLE_CORROBORATED_BY_CLASS_MEMBER: usize = 0;
/// Of those, entries the register also carries as the same class and member.
pub const TABLE_CORROBORATED_BY_REGISTER: usize = 0;
/// Of those, entries whose spelling the register carries somewhere.
pub const TABLE_CORROBORATED_BY_REGISTER_SPELLING: usize = 0;
/// Uses the local layer already carried and this table does not repeat.
pub const TABLE_LOCAL_OVERLAP: usize = 0;
/// Uses the interprocedural layer already carried and this table does not repeat.
pub const TABLE_INTERPROC_OVERLAP: usize = 0;

/// Table constructors the flow created.
pub const TABLE_CONSTRUCTORS: u32 = 630435;
/// Globals the corpus creates exactly once from a table constructor.
pub const TABLE_NAMED_GLOBALS: usize = 582;
/// Literal-key instance stores into a table the flow follows.
pub const TABLE_LITERAL_STORES: u32 = 180574;
/// Of those, field assignments (`t.k = X:new()`).
pub const TABLE_FIELD_STORES: u32 = 0;
/// Of those, list-constructor positions (`{X:new(), ...}`).
pub const TABLE_LIST_STORES: u32 = 180510;
/// Of those, named-field constructor positions (`{k = X:new()}`).
pub const TABLE_MAP_STORES: u32 = 64;
/// Stores into a followed table by a runtime key: not followed.
pub const TABLE_DYNAMIC_STORES: u32 = 14683;
/// Reads of a followed table by a literal key.
pub const TABLE_LITERAL_READS: u32 = 1069;
/// Of those, reads of a key no instance was stored at.
pub const TABLE_EMPTY_READS: u32 = 876;
/// Of those, reads of a key a non-instance store leaves unstable.
pub const TABLE_UNSTABLE_READS: u32 = 193;
/// Of those, reads of a key several classes reach.
pub const TABLE_AMBIGUOUS_READS: u32 = 0;

/// Every table member, in (class, name) order.
#[rustfmt::skip]
pub static TABLE_SURFACE: [InstanceEntry; 0] = [
];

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

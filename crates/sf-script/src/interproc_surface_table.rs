// SPDX-License-Identifier: GPL-3.0-or-later
//! The instance members the shipped chunks reach across a **function boundary**: as data.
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
//! it left through a `return`, an argument, or a global. It is **3 members** of
//! **111 class tables** (the same measured classes), of which **3** have a
//! member here. No entry repeats a local entry: **0** uses the local flow already carries
//! are excluded, so a census can attribute a difference to this layer alone.
//!
//! **The instrument.** A monotone fixed point over the corpus's call graph: a function's **return
//! summary** is the set of classes whose `new` result it can hand back, and a call site turns that
//! summary into an instance token which its own local flow follows. Symmetrically, each call site
//! contributes its argument classes to the callee's **parameter slots**, and a global the corpus
//! assigns exactly once (or that one straight run writes and reads) carries its class to the read.
//! Callees are resolved through a closure this instruction creates (`OP_CLOSURE`) or a global the
//! corpus assigns exactly once; a name with more than one write is refused
//! (34 names). The iteration took 5 rounds on this corpus (the bound is
//! 8); a run that hits the bound says so.
//!
//! **Precision: a name is placed on one class or not at all.** A value that may be one of several
//! classes is a `Candidates` token; a use on it is **refused** (14 index uses,
//! 859 calls through an ambiguous global). Every entry below is a use on a single
//! provable class: 2 uses crossed a `return`, 0 an argument,
//! 13 a global.
//!
//! **Corroboration.** 3 of 3 entries have an independent signal: 0
//! are a member of the same class in `member_surface_table` (the class table itself), 0
//! are the register's **same class and member** (such an entry also reuses the register's decoded
//! arity), and 3 have their **spelling** attested by the register somewhere (a free
//! function or a method of another class). The last signal attests the name, not the placement,
//! and is counted apart.
//!
//! **What it cannot see, stated not guessed.** A value stored in a table keyed by a runtime value,
//! a value written into a table constructor, a value that crosses a coroutine, a method called
//! through a variable, and a function stored in a table field are **not** followed. 3237
//! index uses were on a parameter no call site was seen to fill. That is why this remains a
//! **lower bound**.

use crate::host::MemberShape;
use crate::instance_surface_table::InstanceEntry;

/// Interprocedural instance members of the class tables.
pub const INTERPROC_ENTRIES: usize = 3;
/// Interprocedural members reached through `:`.
pub const INTERPROC_METHODS: usize = 3;
/// Interprocedural members called through `.` or `[key]`.
pub const INTERPROC_FUNCTIONS: usize = 0;
/// Interprocedural members used as an index base.
pub const INTERPROC_TABLES: usize = 0;
/// Interprocedural members only read as a value.
pub const INTERPROC_SCALARS: usize = 0;
/// Classes with at least one interprocedural member.
pub const INTERPROC_CLASSES_WITH_MEMBERS: usize = 3;
/// Distinct interprocedural member spellings.
pub const INTERPROC_NAMES: usize = 3;
/// Entries whose uses crossed a `return`.
pub const INTERPROC_VIA_RETURN: usize = 1;
/// Entries whose uses crossed an argument.
pub const INTERPROC_VIA_PARAMETER: usize = 0;
/// Entries whose uses crossed a global.
pub const INTERPROC_VIA_GLOBAL: usize = 2;
/// Entries with an independent corroborating signal.
pub const INTERPROC_CORROBORATED: usize = 3;
/// Of those, entries the class table carries as its own member.
pub const INTERPROC_CORROBORATED_BY_CLASS_MEMBER: usize = 0;
/// Of those, entries the tolua register also carries.
pub const INTERPROC_CORROBORATED_BY_REGISTER: usize = 0;
/// Of those, entries whose spelling the tolua register carries somewhere.
pub const INTERPROC_CORROBORATED_BY_REGISTER_SPELLING: usize = 3;
/// Uses the local flow already carried and this table does not repeat.
pub const INTERPROC_LOCAL_OVERLAP: usize = 0;

/// Every interprocedural member, in (class, name) order.
#[rustfmt::skip]
pub static INTERPROC_SURFACE: [InstanceEntry; 3] = [
    InstanceEntry { class: "CDrwParticleMovie", name: "SetNumberOfParticles", shape: MemberShape::Method, evidence: "global", reads: 1, calls: 1, method_calls: 1, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CGdsDbTimeElapsed", name: "SetUpdateInterval", shape: MemberShape::Method, evidence: "return", reads: 2, calls: 2, method_calls: 2, indexes: 0, values: 0, register: None },
    InstanceEntry { class: "CGdsFigureSpawn", name: "AddUnit", shape: MemberShape::Method, evidence: "global", reads: 12, calls: 12, method_calls: 12, indexes: 0, values: 0, register: None },
];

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

// SPDX-License-Identifier: GPL-3.0-or-later
//! Deriving the member surface: the fields and methods the corpus reads on a host table.
//!
//! The global scan ([`crate::host_scan`]) stops one level above the engine's real API. A
//! `CGds*` entry is a **class table**; what the corpus does with it is `CGdsFigureAlive:new(...)`,
//! and `new` is a *member*, not a global. The execution census says how much that matters: of
//! the 1,090 chunks still blocked in a shared state with the 765-name host surface installed,
//! **895 stop at an index of a nil** - a member of a value the surface provided
//! (`evidence/wave-t-07-hosts.md` §4.2). This module derives that second surface from the same
//! corpus, with the same discipline: a member enters the table only if the corpus's use of it is
//! visible, and its shape is a use fact.
//!
//! **Population.** The owners are the tables in [`crate::host_surface_table::HOST_SURFACE`]
//! (`HostShape::Table`, 126 names), plus - at depth 2 and deeper - the members reached through
//! them by a **literal** key, because a table the stub provides is exactly where the residual
//! stops. A path is at most [`MAX_MEMBER_DEPTH`] components; a key that is not a string literal
//! (`t[k]`) has no measurable spelling and is counted apart as a *dynamic index*.
//!
//! **Two instruments over one corpus.** The `source` columns come from the 10,523 official
//! sources (the same bounded walk, see [`crate::host_scan::visit_sources`]); the `reads`
//! columns come from the 10,518 shipped compiled chunks, where `OP_GETDOTTED` / `OP_PUSHSELF`
//! immediately after the owner's `OP_GETGLOBAL` names the member. Both are reported, because
//! the source corpus and the compiled corpus drift (104 scripts) and neither is the other's
//! authority.
//!
//! **Shape is a use fact, as it is for globals.** A member seen through `:` anywhere is a
//! [`MemberShape::Method`] (the receiver is implicit). One called through `.` or `[key]` and
//! never indexed is a [`MemberShape::Function`]. One used as an index base is a
//! [`MemberShape::Table`]. One only read as a value is a [`MemberShape::Scalar`]. A member used
//! both as a callee and as an index base gets the callable shape and is counted in `mixed`,
//! for the same reason the global policy does it: Lua 4.0 has no `call` event for tables.
//!
//! **A member a source writes is a script's member, not the host's.** An assignment target
//! (`t.f = ...`) and a function definition (`function t.f() ... end`) are counted apart, and a
//! written member is excluded from the surface - the exact analogue of the global scan's
//! subtraction of every name a chunk writes. Two members of `tolua` are excluded this way because
//! `script/tool_lua.lua` defines them, which is also why they exist in a shared state and not in
//! an isolated one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use sf_lua::ast::{Block, Chunk, Expr, Field, FunctionProto, Stat, VarRef};

use crate::host::MemberShape;
use crate::host_scan::{self, SourceWalk, MAX_DEPTH};

/// The most path components one member path may have (a guard, not a corpus fact).
pub const MAX_MEMBER_DEPTH: usize = 8;

/// How the corpus uses one member.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemberUses {
    /// Source: positions where the member is a call's callee, `t.f(...)` or `t:f(...)`.
    pub calls: u32,
    /// Source: the subset of `calls` reached through `:` - the receiver is implicit.
    pub method_calls: u32,
    /// Source: positions where the member is an index's base (`t.f.x`, `t.f[k]`).
    pub indexes: u32,
    /// Source: anywhere else - an argument, an operand, a condition, a returned value.
    pub values: u32,
    /// Source: positions that **write** the member - an assignment target (`t.f = ...`) or a
    /// function definition (`function t.f() ... end`). A written member is a member a script
    /// defines, not a host member, so it is excluded from the surface exactly as the global scan
    /// subtracts every name a chunk writes.
    pub writes: u32,
    /// Bytecode: `OP_GETDOTTED` / `OP_PUSHSELF` occurrences naming this member.
    pub reads: u32,
    /// Bytecode: of `reads`, the ones followed by `OP_CALL` / `OP_TAILCALL`.
    pub op_calls: u32,
    /// Bytecode: of `reads`, the ones followed by another index instruction.
    pub op_indexes: u32,
    /// Bytecode: of `reads`, the ones reached by `OP_PUSHSELF` (a `:` call).
    pub op_self: u32,
}

impl MemberUses {
    /// Whether the source walk saw this member at all.
    pub fn has_source_use(self) -> bool {
        self.calls > 0 || self.indexes > 0 || self.values > 0
    }
}

/// One derived member entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivedMember {
    /// The owner's path: a host table name, or a dotted path into one.
    pub owner: String,
    /// The member's spelling, byte for byte as the source or chunk carries it.
    pub name: String,
    /// The shape the corpus's use asks for.
    pub shape: MemberShape,
    /// Where the shape came from: `source`, `instruction`, or `none`.
    pub evidence: &'static str,
    /// Bytecode occurrences.
    pub reads: u32,
    /// Source call positions.
    pub calls: u32,
    /// Source `:` call positions.
    pub method_calls: u32,
    /// Source index-base positions.
    pub indexes: u32,
    /// Source positions that are neither a callee nor an index base.
    pub values: u32,
    /// The tolua register's class-method address when the register carries this class+member.
    pub register: Option<u32>,
}

/// The whole member derivation, before it is written down as Rust.
#[derive(Clone, Debug, Default)]
pub struct MemberScan {
    /// One entry per measured member, in (owner, name) order.
    pub entries: Vec<DerivedMember>,
    /// Owner tables scanned (the table-shaped host names).
    pub owners: usize,
    /// Owners that have at least one member.
    pub owners_with_members: usize,
    /// Distinct owner paths of any depth with a member.
    pub paths: usize,
    /// Deepest owner path seen, in components.
    pub depth: usize,
    /// Index expressions on an owner whose key is not a string literal: no spelling to record.
    pub dynamic_indexes: u32,
    /// Owners that appear as such a dynamic base (their keys are unmeasurable).
    pub dynamic_owners: usize,
    /// Members whose shape is `Method`.
    pub methods: usize,
    /// Members whose shape is `Function`.
    pub functions: usize,
    /// Members whose shape is `Table`.
    pub tables: usize,
    /// Members whose shape is `Scalar`.
    pub scalars: usize,
    /// Members used as a callee *and* as an index base: one stub value cannot serve both.
    pub mixed: usize,
    /// Members a *source writes* (`t.f = ...`, `function t.f() ... end`): a script's own member,
    /// excluded from the surface as the global scan excludes written globals.
    pub written: usize,
    /// Of `written`, the ones no source also reads.
    pub written_only: usize,
    /// Members whose shape is not backed by a source use (bytecode fallback, or none).
    pub without_source_evidence: usize,
    /// Members a register class+name spelling also carries.
    pub register_members: usize,
    /// Entries whose owner is not itself an entry (a path that skipped a level).
    pub orphans: usize,
    /// Chunks that did not undump (their members are therefore not in the bytecode columns).
    pub load_failures: usize,
    /// The source walk's own numbers.
    pub sources: SourceWalk,
}

/// The shape policy for a member, in one place, so the generated table and its test agree.
///
/// Source evidence wins over instruction evidence; within a source, `:` beats a plain call,
/// a call beats an index, and an index beats a bare value - the same order the global policy
/// uses, extended with the method form Lua 4.0 makes visible in the syntax.
pub fn shape_for(uses: MemberUses) -> (MemberShape, &'static str) {
    if uses.has_source_use() {
        if uses.method_calls > 0 {
            (MemberShape::Method, "source")
        } else if uses.calls > 0 {
            (MemberShape::Function, "source")
        } else if uses.indexes > 0 {
            (MemberShape::Table, "source")
        } else {
            (MemberShape::Scalar, "source")
        }
    } else if uses.op_self > 0 {
        (MemberShape::Method, "instruction")
    } else if uses.op_calls > 0 {
        (MemberShape::Function, "instruction")
    } else if uses.op_indexes > 0 {
        (MemberShape::Table, "instruction")
    } else if uses.reads > 0 {
        // A bare `OP_GETDOTTED` with nothing after it: the value is read and not used as a
        // call or a base in that instruction stream. That is a weak signal, and the tag says
        // so; it is the instruction-level analogue of the global policy's `Scalar`.
        (MemberShape::Scalar, "instruction")
    } else {
        (MemberShape::Scalar, "none")
    }
}

/// Derive the member surface.
///
/// `owners` are the table spellings to root the scan at; `source_root` is the official source
/// tree; `chunks` are `case-folded stored path -> bytes`, used only for the bytecode columns
/// (pass an empty slice to skip that half).
pub fn derive(
    owners: &BTreeSet<String>,
    source_root: &Path,
    chunks: &[(String, Vec<u8>)],
) -> MemberScan {
    let mut uses: BTreeMap<(String, String), MemberUses> = BTreeMap::new();
    let mut dynamic: BTreeMap<String, u32> = BTreeMap::new();
    let sources = {
        let mut walker = MemberWalker {
            owners,
            uses: &mut uses,
            dynamic: &mut dynamic,
        };
        host_scan::visit_sources(source_root, &mut |chunk| walker.walk_chunk(chunk))
    };

    let mut load_failures = 0usize;
    for (key, bytes) in chunks {
        match sf_lua::undump(&format!("pak `{key}'"), bytes) {
            Ok(proto) => scan_ops(&proto, owners, &mut uses, 0),
            Err(_) => load_failures = load_failures.saturating_add(1),
        }
    }

    let mut scan = MemberScan {
        owners: owners.len(),
        dynamic_indexes: dynamic.values().copied().sum(),
        dynamic_owners: dynamic.len(),
        load_failures,
        sources,
        ..MemberScan::default()
    };

    for ((owner, name), counts) in uses {
        if counts.writes > 0 {
            // A member a source defines is that script's member, not an engine host member:
            // excluded, and named in the counts rather than silently dropped.
            scan.written = scan.written.saturating_add(1);
            if !counts.has_source_use() {
                scan.written_only = scan.written_only.saturating_add(1);
            }
            continue;
        }
        let (shape, evidence) = shape_for(counts);
        match shape {
            MemberShape::Method => scan.methods = scan.methods.saturating_add(1),
            MemberShape::Function => scan.functions = scan.functions.saturating_add(1),
            MemberShape::Table => scan.tables = scan.tables.saturating_add(1),
            MemberShape::Scalar => scan.scalars = scan.scalars.saturating_add(1),
        }
        if counts.calls > 0 && counts.indexes > 0 {
            scan.mixed = scan.mixed.saturating_add(1);
        }
        if evidence != "source" {
            scan.without_source_evidence = scan.without_source_evidence.saturating_add(1);
        }
        let register = register_address(&owner, &name);
        if register.is_some() {
            scan.register_members = scan.register_members.saturating_add(1);
        }
        scan.entries.push(DerivedMember {
            reads: counts.reads,
            calls: counts.calls,
            method_calls: counts.method_calls,
            indexes: counts.indexes,
            values: counts.values,
            owner,
            name,
            shape,
            evidence,
            register,
        });
    }

    // A path that skipped a level could not be installed (nothing to hang it on), so it is
    // counted rather than silently accepted; the test asserts the count is zero.
    let paths: BTreeSet<&str> = scan
        .entries
        .iter()
        .map(|entry| entry.owner.as_str())
        .collect();
    for entry in &scan.entries {
        if let Some((parent, _)) = entry.owner.rsplit_once('.') {
            if !paths.contains(parent) {
                scan.orphans = scan.orphans.saturating_add(1);
            }
        }
        scan.depth = scan.depth.max(entry.owner.split('.').count());
    }
    scan.paths = paths.len();
    scan.owners_with_members = paths.iter().filter(|path| !path.contains('.')).count();
    scan
}

/// The register's address for a class method, when the owner is a register class.
///
/// Only a depth-1 owner can be a register class: the register installs one table per class and
/// knows nothing about fields inside it.
fn register_address(owner: &str, name: &str) -> Option<u32> {
    if owner.contains('.') {
        return None;
    }
    if !crate::surface::CLASS_NAMES.contains(&owner) {
        return None;
    }
    crate::surface::find_method(owner, name).map(|entry| entry.address)
}

/// Walk a chunk's instructions for member reads on an owner table.
///
/// `OP_GETGLOBAL` pushes one value; an `OP_GETDOTTED` / `OP_PUSHSELF` immediately after it pops
/// exactly that value and indexes it by a constant name. Adjacency is therefore sound for the
/// first component of a chain, and after a `OP_GETDOTTED` the top of the stack is the member's
/// value, so the walk continues along the chain while the instructions stay adjacent. The
/// argument of both opcodes is a string-constant index, as for `OP_GETGLOBAL`.
pub fn scan_ops(
    proto: &sf_lua::BcProto,
    owners: &BTreeSet<String>,
    uses: &mut BTreeMap<(String, String), MemberUses>,
    depth: usize,
) {
    if depth > MAX_DEPTH {
        return;
    }
    let call = sf_lua::bcexec::OP_CALL;
    let tailcall = sf_lua::bcexec::OP_TAILCALL;
    let dotted = sf_lua::bcexec::OP_GETDOTTED;
    let self_call = sf_lua::bcexec::OP_PUSHSELF;
    let index_ops = [
        sf_lua::bcexec::OP_GETDOTTED,
        sf_lua::bcexec::OP_GETTABLE,
        sf_lua::bcexec::OP_GETINDEXED,
        sf_lua::bcexec::OP_PUSHSELF,
    ];
    for (position, &word) in proto.code.iter().enumerate() {
        if word & 0x3f != sf_lua::bcexec::OP_GETGLOBAL {
            continue;
        }
        let k = (word >> 6) as usize;
        let Some(Some(bytes)) = proto.kstr.get(k) else {
            continue;
        };
        let Ok(root) = std::str::from_utf8(bytes) else {
            continue;
        };
        if !owners.contains(root) {
            continue;
        }
        let mut path = root.to_string();
        let mut at = position.saturating_add(1);
        while at < proto.code.len() && path.split('.').count() <= MAX_MEMBER_DEPTH {
            let next_word = match proto.code.get(at) {
                Some(word) => *word,
                None => break,
            };
            let op = next_word & 0x3f;
            if op != dotted && op != self_call {
                break;
            }
            let m = (next_word >> 6) as usize;
            let Some(Some(name_bytes)) = proto.kstr.get(m) else {
                break;
            };
            let Ok(name) = std::str::from_utf8(name_bytes) else {
                break;
            };
            // A dot in a member spelling is legal Lua (`t["a.b"]`), but this table writes paths
            // as dotted strings; such a key cannot be represented, so it is not recorded.
            if name.contains('.') {
                break;
            }
            let slot = uses.entry((path.clone(), name.to_string())).or_default();
            slot.reads = slot.reads.saturating_add(1);
            if op == self_call {
                slot.op_self = slot.op_self.saturating_add(1);
            }
            let after = proto.code.get(at.saturating_add(1)).map(|w| w & 0x3f);
            if after == Some(call) || after == Some(tailcall) {
                slot.op_calls = slot.op_calls.saturating_add(1);
            } else if after.map(|op| index_ops.contains(&op)).unwrap_or(false) {
                slot.op_indexes = slot.op_indexes.saturating_add(1);
            }
            path.push('.');
            path.push_str(name);
            at = at.saturating_add(1);
        }
    }
    for sub in &proto.kproto {
        scan_ops(sub, owners, uses, depth.saturating_add(1));
    }
}

/// Where a member reference sits, syntactically.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Callee,
    Base,
    Value,
    /// An assignment target or a function definition: a write, not a read.
    Write,
}

struct MemberWalker<'a> {
    owners: &'a BTreeSet<String>,
    uses: &'a mut BTreeMap<(String, String), MemberUses>,
    dynamic: &'a mut BTreeMap<String, u32>,
}

impl MemberWalker<'_> {
    fn walk_chunk(&mut self, chunk: &Chunk) {
        self.walk_proto(&chunk.proto, 0);
    }

    /// The owner path an expression names, if it is a host table reached through literal keys.
    fn owner_path(&self, expr: &Expr) -> Option<Vec<String>> {
        match expr {
            Expr::Var(VarRef::Global(name)) => {
                let text = std::str::from_utf8(name).ok()?;
                if !self.owners.contains(text) {
                    return None;
                }
                Some(vec![text.to_string()])
            }
            Expr::Index(base, key) => {
                let mut path = self.owner_path(base)?;
                if path.len() >= MAX_MEMBER_DEPTH {
                    return None;
                }
                path.push(literal_key(key)?);
                Some(path)
            }
            _ => None,
        }
    }

    fn record(&mut self, path: &[String], name: &str, position: Position, method: bool) {
        let owner = path.join(".");
        let slot = self.uses.entry((owner, name.to_string())).or_default();
        match position {
            Position::Callee => {
                slot.calls = slot.calls.saturating_add(1);
                if method {
                    slot.method_calls = slot.method_calls.saturating_add(1);
                }
            }
            Position::Base => slot.indexes = slot.indexes.saturating_add(1),
            Position::Value => slot.values = slot.values.saturating_add(1),
            Position::Write => slot.writes = slot.writes.saturating_add(1),
        }
    }

    fn walk_proto(&mut self, proto: &FunctionProto, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        self.walk_block(&proto.body, depth.saturating_add(1));
    }

    fn walk_block(&mut self, block: &Block, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for stat in &block.stats {
            self.walk_stat(stat, depth.saturating_add(1));
        }
    }

    fn walk_stat(&mut self, stat: &Stat, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        match stat {
            Stat::Call(expr) => self.walk_expr(expr, Position::Value, depth),
            Stat::Assign(lhs, rhs) => {
                // The left-hand side is a write (`t.f = ...`), the right-hand side is a read.
                for expr in lhs {
                    self.walk_expr(expr, Position::Write, depth);
                }
                for expr in rhs {
                    self.walk_expr(expr, Position::Value, depth);
                }
            }
            Stat::Do(block) => self.walk_block(block, depth),
            Stat::While(cond, block) => {
                self.walk_expr(cond, Position::Value, depth);
                self.walk_block(block, depth);
            }
            Stat::Repeat(block, cond) => {
                self.walk_block(block, depth);
                self.walk_expr(cond, Position::Value, depth);
            }
            Stat::If(clauses, otherwise) => {
                for (cond, block) in clauses {
                    self.walk_expr(cond, Position::Value, depth);
                    self.walk_block(block, depth);
                }
                if let Some(block) = otherwise.as_deref() {
                    self.walk_block(block, depth);
                }
            }
            Stat::NumFor(_, first, last, step, block) => {
                self.walk_expr(first, Position::Value, depth);
                self.walk_expr(last, Position::Value, depth);
                if let Some(step) = step {
                    self.walk_expr(step, Position::Value, depth);
                }
                self.walk_block(block, depth);
            }
            Stat::GenFor(_, exprs, block) => {
                for expr in exprs {
                    self.walk_expr(expr, Position::Value, depth);
                }
                self.walk_block(block, depth);
            }
            Stat::Function(target, proto) => {
                // `function t.f() ... end` defines the member: a write, not a read of it.
                self.walk_expr(target, Position::Write, depth);
                self.walk_proto(proto, depth);
            }
            Stat::Local(_, exprs) | Stat::Return(exprs) => {
                for expr in exprs {
                    self.walk_expr(expr, Position::Value, depth);
                }
            }
            Stat::Break => {}
        }
    }

    fn walk_expr(&mut self, expr: &Expr, position: Position, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        match expr {
            Expr::Index(base, key) => {
                // `t.f` / `t["f"]` on an owner path names a member in this position; the base,
                // walked as a base, names the parent member (if any) one level up.
                if let Some(path) = self.owner_path(base) {
                    match literal_key(key) {
                        Some(name) => self.record(&path, &name, position, false),
                        None => {
                            let owner = path.join(".");
                            let slot = self.dynamic.entry(owner).or_insert(0);
                            *slot = slot.saturating_add(1);
                        }
                    }
                }
                self.walk_expr(base, Position::Base, depth.saturating_add(1));
                self.walk_expr(key, Position::Value, depth.saturating_add(1));
            }
            Expr::Method(receiver, name, args) => {
                // A method call indexes the receiver by the method's name, with the receiver
                // passed implicitly - the one member form Lua 4.0 makes visible in the syntax.
                if let Some(path) = self.owner_path(receiver) {
                    let Ok(text) = std::str::from_utf8(name) else {
                        return;
                    };
                    if !text.contains('.') {
                        self.record(&path, text, Position::Callee, true);
                    }
                }
                self.walk_expr(receiver, Position::Base, depth.saturating_add(1));
                for value in args {
                    self.walk_expr(value, Position::Value, depth.saturating_add(1));
                }
            }
            Expr::Function(proto) => self.walk_proto(proto, depth.saturating_add(1)),
            Expr::Table(fields) => {
                for field in fields {
                    match field {
                        Field::List(value) | Field::Named(_, value) => {
                            self.walk_expr(value, Position::Value, depth.saturating_add(1));
                        }
                        Field::Keyed(key, value) => {
                            self.walk_expr(key, Position::Value, depth.saturating_add(1));
                            self.walk_expr(value, Position::Value, depth.saturating_add(1));
                        }
                    }
                }
            }
            Expr::Call(callee, args) => {
                self.walk_expr(callee, Position::Callee, depth.saturating_add(1));
                for value in args {
                    self.walk_expr(value, Position::Value, depth.saturating_add(1));
                }
            }
            Expr::And(left, right) | Expr::Or(left, right) | Expr::Bin(_, left, right) => {
                self.walk_expr(left, Position::Value, depth.saturating_add(1));
                self.walk_expr(right, Position::Value, depth.saturating_add(1));
            }
            Expr::Un(_, inner) => self.walk_expr(inner, Position::Value, depth.saturating_add(1)),
            _ => {}
        }
    }
}

/// A literal string key, if the expression is one and it can be a path component.
fn literal_key(expr: &Expr) -> Option<String> {
    let Expr::Str(bytes) = expr else {
        return None;
    };
    let text = std::str::from_utf8(bytes).ok()?;
    if text.contains('.') {
        return None;
    }
    Some(text.to_string())
}

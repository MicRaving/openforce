// SPDX-License-Identifier: GPL-3.0-or-later
//! Deriving the instance surface **across function boundaries**: the members a script calls on a
//! `new` result that the function it was constructed in does not keep in a local.
//!
//! The local flow ([`crate::instance_scan`]) follows a constructor result only while it stays in
//! the same straight-line run: **1** result bound to a local and **24** indexed directly, out of
//! **413** constructor calls. The other **397** leave the local flow (13 stored in a global, 128
//! passed as arguments, 52 returned, 204 written into a table, 2 dropped), and the shared census
//! then stops on their member names (`evidence/wave-v-07-instances.md` §5). This module follows
//! two of those escapes:
//!
//! * **`return` -> call site.** A function's *return summary* is the set of classes whose `new`
//!   result it can hand back; a call to that function then produces an instance token at the call
//!   site, and the call site's own local flow follows it exactly as it follows `X:new()`.
//! * **argument -> parameter.** Each call site contributes the classes of its argument tokens to
//!   the callee's parameter slots; a parameter that is indexed or called on is a member use when
//!   exactly one class reaches it.
//!
//! **The call graph is resolved statically and only where that is unambiguous.** A callee is
//! either a closure this instruction creates (`OP_CLOSURE`, whose sub-prototype is known
//! exactly), or a global whose name the corpus assigns **exactly once** and only ever from a
//! closure. A name with two definitions, or with any other write, is not resolved: it is counted
//! (`ambiguous_globals`) and its calls produce no instance. A method called through a variable, a
//! function stored in a table field, and a value crossing a coroutine are not resolved at all;
//! they are stated in the result, not guessed.
//!
//! **Bounded, deterministic, no recursion at analysis time.** There is no recursive interpreter
//! here: summaries and parameter sets are a **monotone fixed point** over a fixed number of
//! rounds ([`MAX_INTERPROC_ROUNDS`]), each round reading the previous round's maps in ascending
//! [`ProtoId`] order. A set can only grow, every set is a subset of the measured classes, so the
//! iteration always terminates; the round cap is a guard, and a non-converged run sets
//! [`InterprocScan::refused_round_cap`] rather than pretending it converged. A self-recursive
//! function simply never gains a return class from itself.
//!
//! **Precision is a rule, not a hope.** An instance token carries one class
//! ([`Token::Instance`]) or several ([`Token::Candidates`]). A **use on a multi-class value is
//! refused**: it is counted (`ambiguous_indexes` / `ambiguous_parameter_indexes`) and produces no
//! surface entry, because a name reached through such a value cannot be placed on one class. The
//! same rule applies to parameters. So every entry in the table is a use on a **single provable
//! class**.
//!
//! **What it still cannot see** (each counted or stated, never guessed):
//!
//! * a value stored in a table keyed by a runtime value, or written into a table constructor: the
//!   element is not typed, so a later read has no class;
//! * a value that crosses a coroutine (`coroutine.create` / `resume`): the resumed function is not
//!   in the call graph;
//! * a method called through a variable (`local f = obj.method; f(obj)`): the member token is a
//!   value, not a callee in this flow;
//! * a function stored in a table field and called through it (`M.Foo()`), and a global written
//!   more than once: counted as ambiguous / not resolved;
//! * any value that leaves through a branch whose two sides disagree: the flow starts a fresh
//!   segment at every jump, exactly as the local flow does, and can lose a binding - never invent
//!   one.
//!
//! **The third layer: a constant-keyed table.** A `new` result is often written into a table
//! rather than indexed on the spot (**180,295** returned-instance positions do so). This module
//! also follows a table by identity: a table the same straight run creates, or a global the
//! corpus creates **exactly once** from a table constructor. A store at a **literal** key - a
//! string or an integer constant, or a list/named-field constructor position - gives that key a
//! shape; a read of the same key yields the instance and the member used on it is recorded with
//! [`Boundary::Table`] or [`Boundary::NamedTable`]. The rule is the same as everywhere here:
//! **one class or no entry**. A key some store leaves non-instance is refused (`other`), a key
//! with several classes is a `Candidates` token, and both are counted. Inside one run the last
//! store before the read wins (the run has one order); a named table's corpus-wide shape is a
//! **monotone map in the same fixed point**, so it cannot oscillate. The table layer keeps its
//! own use map: adding it cannot change an entry or a count of the two earlier layers.
//!
//! **What the table layer cannot see, stated not guessed.** A table keyed by a runtime value
//! (`t[k]`, `for k, v in t`), a table written into another table (one level only), a table passed
//! as an argument or returned (the identity is lost at the call), a coroutine's locals, and an
//! **upvalue** table (`OP_PUSHUPVALUE` is not typed) are **not followed** and are counted where
//! the flow reaches them. A named table's read also carries one assumption the run-local kind
//! does not: that the corpus's write happens before the read at run time - the instrument proves
//! *which class the corpus can put at that key*, not the order. On this corpus the layer derives
//! **no** entry, and `evidence/wave-x-07-tables.md` gives the composition that explains why.

use std::collections::{BTreeMap, BTreeSet};

use crate::host::MemberShape;
use crate::instance_scan::{shape_for, DerivedInstance, InstanceUses};

/// The deepest compiled-function nesting the program index descends (a guard, not a corpus fact).
pub const MAX_PROTO_DEPTH: usize = 128;

/// The most fixed-point rounds the summaries are iterated. A monotone lattice over the measured
/// classes reaches its fixed point long before this; the cap exists so a pathological corpus can
/// never make the instrument run unbounded, and a run that hits it says so.
pub const MAX_INTERPROC_ROUNDS: usize = 8;

/// The most followed-table reads the report keeps as examples. A bound, not a corpus fact: the
/// counters carry the full population, the notes exist so a reader can check one.
pub const MAX_TABLE_READ_NOTES: usize = 40;

/// `bcexec`'s signed-argument excess (`MAXARG_S`), repeated because it is private there.
const MAXARG_S: i64 = (1 << 25) - 1;

/// Where a class token crossed a function boundary, for the report and for the entry's evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Boundary {
    /// Constructed and used without crossing a call or a `return`.
    Direct,
    /// Handed back by a function's `return` and used at the call site.
    Returned,
    /// Passed as an argument and used on the callee's parameter.
    Parameter,
    /// Stored in a global the corpus assigns exactly once, and read somewhere else.
    Global,
    /// Written into a table this straight run creates, with a literal key, and read back in the
    /// same run. No cross-run assumption: on this path the write precedes the read.
    Table,
    /// Written into a literal key of a global table the corpus creates exactly once, and read
    /// back somewhere in the corpus. The table is the same object; the *order* of the write and
    /// the read is not established (see the module's stated bounds).
    NamedTable,
}

impl Boundary {
    /// The word the generated table carries in `evidence`.
    pub fn word(self) -> &'static str {
        match self {
            Boundary::Direct => "flow",
            Boundary::Returned => "return",
            Boundary::Parameter => "parameter",
            Boundary::Global => "global",
            Boundary::Table => "table",
            Boundary::NamedTable => "table-global",
        }
    }

    /// Whether the token was carried by a table read.
    fn is_table_boundary(self) -> bool {
        matches!(self, Boundary::Table | Boundary::NamedTable)
    }
}

/// A literal table key: a string constant or an integer constant. Anything else is a runtime key
/// and is counted, never interpreted.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TableKey {
    /// A string constant from `kstr`, or a string literal pushed in the run.
    Str(String),
    /// An integer constant: a `PUSHINT`, an integral `PUSHNUM`, or a `SETLIST` position.
    Int(i64),
}

impl TableKey {
    /// The key as a word, for the report.
    pub fn word(&self) -> String {
        match self {
            TableKey::Str(name) => format!("[{name:?}]"),
            TableKey::Int(n) => format!("[{n}]"),
        }
    }
}

/// The identity of one table value the flow follows.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum TableId {
    /// A table this straight run created; the shape is path-local.
    Run(u32),
    /// A global the corpus creates exactly once from a table constructor.
    Named(String),
}

/// What the corpus can put at one literal key of a followed table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TableShape {
    /// The classes stored there by constructor results.
    classes: BTreeSet<String>,
    /// Stores whose value the flow cannot prove is such an instance (another kind of value, an
    /// unresolved call, a parameter). One such store means a read there can see something else,
    /// so the key is refused rather than attributed.
    other: u32,
}

impl TableShape {
    /// Merge another observation into this one, returning whether anything changed.
    fn merge(&mut self, other: &TableShape) -> bool {
        let mut changed = false;
        for class in &other.classes {
            changed |= self.classes.insert(class.clone());
        }
        if other.other > 0 && self.other == 0 {
            self.other = other.other;
            changed = true;
        }
        changed
    }
}

/// One measured instance member, with the boundary the uses crossed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivedInterproc {
    /// The entry as the table stores it.
    pub entry: DerivedInstance,
    /// Uses carried by a returned constructor result.
    pub via_return: u32,
    /// Uses carried by a parameter.
    pub via_parameter: u32,
    /// Uses carried by a global assigned once from a constructor result.
    pub via_global: u32,
    /// Independent corroboration: a member of the same class on the class table itself.
    pub corroborated_by_class_member: bool,
    /// Independent corroboration: the tolua register carries the same class and member.
    pub corroborated_by_register: bool,
    /// Independent corroboration: the tolua register carries the same **spelling** somewhere
    /// (a free function or a method of another class). Weaker than a same-class match - it
    /// attests the name, not the placement - and counted apart for that reason.
    pub corroborated_by_register_spelling: bool,
}

impl DerivedInterproc {
    /// Whether an independent signal corroborates the placement.
    pub fn corroborated(&self) -> bool {
        self.corroborated_by_class_member
            || self.corroborated_by_register
            || self.corroborated_by_register_spelling
    }
}

/// One measured instance member reached through a **constant-keyed table**: the class was stored
/// at a literal key and the member is used on what that key reads back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivedTable {
    /// The entry as the table stores it.
    pub entry: DerivedInstance,
    /// Uses whose write and read were in the same straight run (no ordering assumption).
    pub via_run: u32,
    /// Uses read through a global table created exactly once, written somewhere in the corpus.
    pub via_named: u32,
    /// Independent corroboration: a member of the same class on the class table itself.
    pub corroborated_by_class_member: bool,
    /// Independent corroboration: the tolua register carries the same class and member.
    pub corroborated_by_register: bool,
    /// Independent corroboration: the tolua register carries the same spelling somewhere.
    pub corroborated_by_register_spelling: bool,
}

impl DerivedTable {
    /// Whether an independent signal corroborates the placement.
    pub fn corroborated(&self) -> bool {
        self.corroborated_by_class_member
            || self.corroborated_by_register
            || self.corroborated_by_register_spelling
    }
}

/// The whole interprocedural derivation, before it is written down as Rust.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct InterprocScan {
    /// One entry per measured instance member the local flow did **not** already carry.
    pub entries: Vec<DerivedInterproc>,
    /// One entry per measured instance member the local and interprocedural layers did not
    /// already carry, reached through a constant-keyed table instead.
    pub table_entries: Vec<DerivedTable>,
    /// Class tables the scan rooted at (the same 111 the local flow uses).
    pub classes: usize,
    /// Classes with at least one measured member in this layer.
    pub classes_with_members: usize,
    /// Distinct member spellings across all classes.
    pub names: usize,
    /// Entries whose shape is `Method`.
    pub methods: usize,
    /// Entries whose shape is `Function`.
    pub functions: usize,
    /// Entries whose shape is `Table`.
    pub tables: usize,
    /// Entries whose shape is `Scalar`.
    pub scalars: usize,
    /// Entries used as a callee and as an index base at once.
    pub mixed: usize,
    /// Entries the tolua register also carries as a class method.
    pub registered: usize,
    /// Members a chunk writes on an instance: a script's field, excluded.
    pub written: usize,
    /// Uses measured by **both** layers (the local table already carries them; not repeated here).
    pub local_overlap: usize,
    /// Constructor calls recognised in the final pass.
    pub constructors: u32,
    /// Constructor results bound to a local slot (`local c = X:new()`), for comparability with
    /// the local flow.
    pub local_bindings: u32,
    /// Constructor results indexed without a local (`X:new():m()`), idem.
    pub direct_chains: u32,
    /// Index expressions on an instance whose key is not a constant string: no spelling.
    pub dynamic_indexes: u32,
    /// Member uses carried by a returned constructor result.
    pub uses_via_return: u32,
    /// Member uses carried by a parameter.
    pub uses_via_parameter: u32,
    /// Member uses carried by a global assigned once from a constructor result.
    pub uses_via_global: u32,
    /// Globals assigned once from a constructor result.
    pub global_instances: usize,
    /// The globals that resolved, with the classes they can hold: evidence for the `global`
    /// boundary (a read after the one assignment is followed).
    pub global_instance_names: Vec<(String, Vec<String>)>,
    /// Protos whose return summary is not empty.
    pub functions_with_returns: usize,
    /// Which functions return which classes, as `chunk [:kproto/path] -> classes`. Evidence for
    /// the edge this layer follows, and the reader's way to check one against a chunk.
    pub return_summaries: Vec<ReturnSummary>,
    /// Distinct classes over all return summaries.
    pub returned_classes: usize,
    /// `(proto, slot)` parameter sets that are not empty.
    pub parameter_slots: usize,
    /// Of `parameter_slots`, the ones holding exactly one class.
    pub parameter_slots_unique: usize,
    /// Of `parameter_slots`, the ones holding more than one class.
    pub parameter_slots_ambiguous: usize,
    /// Global names resolved to exactly one closure definition.
    pub global_functions: usize,
    /// Global names the corpus writes more than once (or with another value): not resolved.
    pub ambiguous_globals: usize,
    /// Calls whose callee is a resolved closure.
    pub calls_resolved: u32,
    /// Call results that a return summary turned into an instance token.
    pub return_tokens: u32,
    /// The functions those results came from, most frequent first (at most 20): the edges this
    /// layer actually follows, named so a reader can check one.
    pub return_targets: Vec<(String, u32)>,
    /// Returned-instance tokens consumed by an index: the uses this layer can name.
    pub return_indexed: u32,
    /// Returned-instance tokens passed as a call argument (callee not resolved, or a method).
    pub return_passed: u32,
    /// Returned-instance tokens written into a table (constructor, `SETLIST`, `SETMAP`, a field).
    pub return_tabled: u32,
    /// Returned-instance tokens stored in a global.
    pub return_global: u32,
    /// Returned-instance tokens handed on by another `return`.
    pub return_returned: u32,
    /// Returned-instance tokens consumed by an operation that does not carry them.
    pub return_dropped: u32,
    /// Parameter uses that resolved to exactly one class.
    pub parameter_tokens: u32,
    /// Calls through a global name that is written more than once: refused.
    pub ambiguous_calls: u32,
    /// Index uses on a value with more than one candidate class: refused, no name placed.
    pub ambiguous_indexes: u32,
    /// Index uses on a parameter no call site was seen to fill: unresolved.
    pub unresolved_parameter_indexes: u32,
    /// Fixed-point rounds the summaries needed.
    pub rounds: usize,
    /// Whether the round cap was reached with the maps still changing.
    pub refused_round_cap: bool,
    /// Entries corroborated by an independent signal.
    pub corroborated: usize,
    /// The distinct classes whose members are corroborated by the class table's own members.
    pub corroborated_by_class_member: usize,
    /// The entries the tolua register also carries as a class method.
    pub corroborated_by_register: usize,
    /// The entries whose spelling the tolua register carries somewhere (a free function or a
    /// method of another class).
    pub corroborated_by_register_spelling: usize,
    /// Table entries (the constant-keyed table layer).
    pub table_count: usize,
    /// Table entries whose shape is `Method`.
    pub table_methods: usize,
    /// Table entries whose shape is `Function`.
    pub table_functions: usize,
    /// Table entries whose shape is `Table`.
    pub table_tables: usize,
    /// Table entries whose shape is `Scalar`.
    pub table_scalars: usize,
    /// Classes with at least one table entry.
    pub table_classes_with_members: usize,
    /// Distinct spellings in the table layer.
    pub table_names: usize,
    /// Table entries used as a callee and as an index base at once.
    pub table_mixed: usize,
    /// Members a chunk writes through a table-read instance: a script's field, excluded.
    pub table_written: usize,
    /// Uses that crossed the run-local table boundary.
    pub table_uses_run: u32,
    /// Uses that crossed the named-table boundary.
    pub table_uses_named: u32,
    /// Uses the local layer already carries, excluded from this layer.
    pub table_local_overlap: usize,
    /// Uses the interprocedural layer already carries, excluded from this layer.
    pub table_interproc_overlap: usize,
    /// Table constructors the flow created (`OP_CREATETABLE`).
    pub tables_created: u32,
    /// Globals the corpus creates exactly once from a table constructor.
    pub named_tables: usize,
    /// Instance stores at a literal key of a run-local table.
    pub run_table_stores: u32,
    /// Instance stores at a literal key of a named table.
    pub named_table_stores: u32,
    /// Of the literal-key instance stores, the ones written by a field assignment
    /// (`t.k = X:new()`).
    pub table_stores_settable: u32,
    /// Of the literal-key instance stores, the ones written by a list constructor
    /// (`{X:new(), ...}`).
    pub table_stores_setlist: u32,
    /// Of the literal-key instance stores, the ones written by a named-field constructor
    /// (`{k = X:new()}`).
    pub table_stores_setmap: u32,
    /// Stores into a followed table by a key the flow cannot name: a runtime key.
    pub table_dynamic_stores: u32,
    /// Literal-key stores whose value is not provably one instance (a scalar, an unresolved
    /// call, a parameter): they poison the key.
    pub table_non_instance_stores: u32,
    /// Reads of a followed table by a literal key.
    pub table_reads: u32,
    /// Of those, reads of a run-local table.
    pub table_reads_run: u32,
    /// Of those, reads of a named table.
    pub table_reads_named: u32,
    /// Reads of a literal key no instance was stored at.
    pub table_reads_empty: u32,
    /// Reads of a literal key some store leaves non-instance: refused.
    pub table_reads_unstable: u32,
    /// Reads of a literal key several classes reach: refused.
    pub table_reads_ambiguous: u32,
    /// Indexes of a followed table by a key the flow cannot name (a runtime key).
    pub table_dynamic_keys: u32,
    /// Table values passed as a call argument: not followed.
    pub tables_passed: u32,
    /// Table values handed on by a `return`: not followed.
    pub tables_returned: u32,
    /// Table values stored in a global.
    pub tables_globalled: u32,
    /// Table values written into another table: not followed (one level only).
    pub nested_table_stores: u32,
    /// Table entries corroborated by an independent signal.
    pub table_corroborated: usize,
    /// Of those, entries the class table itself carries.
    pub table_corroborated_by_class_member: usize,
    /// Of those, entries the tolua register carries as the same class and member.
    pub table_corroborated_by_register: usize,
    /// Of those, entries whose spelling the register carries somewhere.
    pub table_corroborated_by_register_spelling: usize,
    /// Up to 40 followed-table reads, each as `chunk [kproto path]: key -> outcome`: the
    /// evidence a reader uses to check why a read did or did not resolve.
    pub table_read_notes: Vec<(String, String, String)>,
    /// Chunks scanned.
    pub chunks: usize,
    /// Chunks that did not undump.
    pub load_failures: usize,
}

/// One function that hands a constructor result back, and the classes it can hand back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReturnSummary {
    /// The chunk (and nested prototype path) the function lives in.
    pub function: String,
    /// The classes whose `new` result it can return.
    pub classes: Vec<String>,
}

/// The identity of one compiled function inside the corpus: its chunk and its path of `kproto`
/// indices from that chunk's root.
///
/// A path, not an address, so two runs over the same bytes produce the same id and the fixed
/// point is deterministic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProtoId(u32);

/// One node of the flattened program.
struct Node {
    chunk: u32,
    path: Vec<u32>,
}

/// The corpus as one program: every chunk's prototype tree, flattened and addressable by id.
struct Program {
    roots: Vec<sf_lua::BcProto>,
    nodes: Vec<Node>,
    /// `(parent, kproto index) -> child`, so `OP_CLOSURE` resolves without a search.
    children: BTreeMap<(ProtoId, u32), ProtoId>,
}

impl Program {
    fn build(roots: Vec<sf_lua::BcProto>) -> Program {
        let mut nodes: Vec<Node> = Vec::new();
        let mut children: BTreeMap<(ProtoId, u32), ProtoId> = BTreeMap::new();
        for (chunk, root) in roots.iter().enumerate() {
            let mut path: Vec<u32> = Vec::new();
            collect(root, chunk as u32, &mut path, &mut nodes, &mut children);
        }
        Program {
            roots,
            nodes,
            children,
        }
    }

    fn ids(&self) -> impl Iterator<Item = ProtoId> {
        (0..self.nodes.len()).map(|index| ProtoId(index as u32))
    }

    fn proto(&self, id: ProtoId) -> Option<&sf_lua::BcProto> {
        let node = self.nodes.get(id.0 as usize)?;
        let mut current = self.roots.get(node.chunk as usize)?;
        for step in &node.path {
            current = current.kproto.get(*step as usize)?;
        }
        Some(current)
    }

    fn child(&self, parent: ProtoId, index: u32) -> Option<ProtoId> {
        self.children.get(&(parent, index)).copied()
    }

    /// A readable name for one prototype: the chunk's stored path, plus the `kproto` path when
    /// the function is nested.
    fn label(&self, id: ProtoId, labels: &[String]) -> String {
        let Some(node) = self.nodes.get(id.0 as usize) else {
            return format!("proto {}", id.0);
        };
        let chunk = labels
            .get(node.chunk as usize)
            .cloned()
            .unwrap_or_else(|| format!("chunk #{}", node.chunk));
        if node.path.is_empty() {
            return chunk;
        }
        let path: Vec<String> = node.path.iter().map(u32::to_string).collect();
        format!("{chunk} [kproto {}]", path.join("."))
    }
}

/// Walk a prototype tree in pre-order, assigning ids and remembering each node's path.
fn collect(
    proto: &sf_lua::BcProto,
    chunk: u32,
    path: &mut Vec<u32>,
    nodes: &mut Vec<Node>,
    children: &mut BTreeMap<(ProtoId, u32), ProtoId>,
) -> ProtoId {
    let id = ProtoId(nodes.len() as u32);
    nodes.push(Node {
        chunk,
        path: path.clone(),
    });
    if path.len() >= MAX_PROTO_DEPTH {
        return id;
    }
    for (index, sub) in proto.kproto.iter().enumerate() {
        path.push(index as u32);
        let child = collect(sub, chunk, path, nodes, children);
        path.pop();
        children.insert((id, index as u32), child);
    }
    id
}

/// A token the flow carries for one stack or slot value.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    /// A value the flow knows nothing about.
    Unknown,
    /// The string constant `name`, used only to recover a key spelling.
    Str(String),
    /// A class table loaded by name.
    Class(String),
    /// The `new` member of a class table: calling it produces an instance.
    Ctor(String),
    /// A closure this instruction created: calling it runs that prototype.
    Closure(ProtoId),
    /// A global name the corpus assigns more than once: calling it is refused, not guessed.
    AmbiguousCall,
    /// `class`'s instance, provably of one class.
    Instance {
        class: String,
        boundary: Boundary,
        bound: bool,
    },
    /// A value that is an instance of one of `classes`: which one the flow cannot say.
    Candidates {
        classes: BTreeSet<String>,
        boundary: Boundary,
    },
    /// The argument at `slot` of the function being scanned.
    Param { slot: usize },
    /// A table value the flow follows by identity: created in this run, or a global created
    /// exactly once.
    Table(TableId),
    /// An integer constant, used only to recover an integer key spelling.
    Int(i64),
    /// An index of an instance: a member whose shape is decided by how the token is consumed.
    Member {
        class: String,
        name: String,
        method: bool,
        boundary: Boundary,
    },
}

impl Token {
    fn is_instance(&self) -> bool {
        matches!(self, Token::Instance { .. } | Token::Candidates { .. })
    }
}

/// What one function's code contributes to the fixed point.
#[derive(Default)]
struct RunOutcome {
    /// Classes the function can return.
    returned: BTreeSet<String>,
    /// Classes passed to each `(callee, slot)`.
    arguments: BTreeMap<(ProtoId, usize), BTreeSet<String>>,
    /// Classes assigned to each global from a constructor result.
    globals: BTreeMap<String, BTreeSet<String>>,
    /// What each named table can hold at each literal key, as observed in this run.
    tables: BTreeMap<String, BTreeMap<TableKey, TableShape>>,
}

/// How a member token is consumed.
#[derive(Clone, Copy)]
enum UseKind {
    Call { method: bool },
    Index,
    Value,
    Write,
}

/// The instruction a table store came from, for the report's composition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StoreKind {
    Field,
    List,
    Map,
}

/// Where a returned instance went, for the residual's composition.
#[derive(Clone, Copy)]
enum ReturnOutcome {
    Passed,
    Tabled,
    Global,
    Returned,
    Dropped,
}

struct Analyzer<'a> {
    program: &'a Program,
    classes: &'a BTreeSet<String>,
    /// Global names assigned from a closure token, with the prototypes assigned to them.
    global_fns: BTreeMap<String, BTreeSet<ProtoId>>,
    /// Every `SETGLOBAL` by name: a name with more than one write is not resolved.
    global_writes: BTreeMap<String, u32>,
    /// The fixed point: classes each function can return.
    returns: BTreeMap<ProtoId, BTreeSet<String>>,
    /// The fixed point: classes reaching each `(function, parameter slot)`.
    params: BTreeMap<(ProtoId, usize), BTreeSet<String>>,
    /// The fixed point: classes assigned to each global, for a global written exactly once.
    global_instances: BTreeMap<String, BTreeSet<String>>,
    /// The fixed point: what each named table can hold at each literal key.
    named_tables: BTreeMap<String, BTreeMap<TableKey, TableShape>>,
    /// Globals whose single write is a table constructor: the tables the flow follows across
    /// runs.
    named_table_names: BTreeSet<String>,
    /// Globals written from a table token, with the number of such writes (pass 0).
    written_tables: BTreeMap<String, u32>,
    /// The current run's own tables, by identity.
    run_tables: BTreeMap<u32, BTreeMap<TableKey, TableShape>>,
    /// The current run's writes to named tables: on this path, the write precedes the read.
    local_tables: BTreeMap<String, BTreeMap<TableKey, TableShape>>,
    /// Table identity sequence inside one run.
    run_table_sequence: u32,
    /// The chunk labels, for the evidence line that names a returning function.
    labels: &'a [String],
    /// The prototype being run, for an evidence line.
    current: ProtoId,
    uses: BTreeMap<(String, String), Uses>,
    table_uses: BTreeMap<(String, String), TableUses>,
    call_targets: BTreeMap<ProtoId, u32>,
    scan: InterprocScan,
}

/// Use counts for one `(class, member)`, with the boundaries the uses crossed.
#[derive(Clone, Copy, Debug, Default)]
struct Uses {
    uses: InstanceUses,
    via_return: u32,
    via_parameter: u32,
    via_global: u32,
}

/// Use counts for one `(class, member)` reached through a constant-keyed table.
#[derive(Clone, Copy, Debug, Default)]
struct TableUses {
    uses: InstanceUses,
    via_run: u32,
    via_named: u32,
}

impl<'a> Analyzer<'a> {
    fn new(
        program: &'a Program,
        classes: &'a BTreeSet<String>,
        labels: &'a [String],
    ) -> Analyzer<'a> {
        Analyzer {
            program,
            classes,
            labels,
            global_fns: BTreeMap::new(),
            global_writes: BTreeMap::new(),
            returns: BTreeMap::new(),
            params: BTreeMap::new(),
            global_instances: BTreeMap::new(),
            named_tables: BTreeMap::new(),
            named_table_names: BTreeSet::new(),
            written_tables: BTreeMap::new(),
            run_tables: BTreeMap::new(),
            local_tables: BTreeMap::new(),
            run_table_sequence: 0,
            current: ProtoId(0),
            uses: BTreeMap::new(),
            table_uses: BTreeMap::new(),
            call_targets: BTreeMap::new(),
            scan: InterprocScan::default(),
        }
    }

    /// Discover the global function assignments, then iterate the fixed point, then collect.
    fn run(&mut self) {
        // Pass 0: the global -> closure map. It does not depend on a summary or a parameter set:
        // `OP_CLOSURE` pushes a known prototype and `OP_SETGLOBAL` pops it. Running the flow with
        // empty maps is enough, and its uses are discarded.
        for id in self.program.ids().collect::<Vec<_>>() {
            let _ = self.run_proto(id, false, true);
        }
        self.scan.global_functions = self
            .global_fns
            .iter()
            .filter(|(name, ids)| ids.len() == 1 && self.unique_write(name))
            .count();
        self.scan.ambiguous_globals = self
            .global_fns
            .keys()
            .filter(|name| {
                self.global_fns.get(*name).map(|ids| ids.len()) != Some(1)
                    || !self.unique_write(name)
            })
            .count();

        // A table is followed across runs only when the corpus creates it **once**: the name is
        // written exactly once in total and that write is a table constructor. A name with a
        // second write can be a different table at run time, so it is not named.
        self.named_table_names = self
            .written_tables
            .iter()
            .filter(|(name, writes)| **writes == 1 && self.unique_write(name))
            .map(|(name, _)| name.clone())
            .collect();
        self.scan.named_tables = self.named_table_names.len();

        // The fixed point. Each round reads the previous maps and writes new ones, so the order
        // inside a round cannot influence the result.
        if !self.program.nodes.is_empty() {
            for round in 0..MAX_INTERPROC_ROUNDS {
                let mut next_returns = self.returns.clone();
                let mut next_params = self.params.clone();
                let mut next_globals = self.global_instances.clone();
                let mut next_tables = self.named_tables.clone();
                let mut changed = false;
                for id in self.program.ids().collect::<Vec<_>>() {
                    let outcome = self.run_proto(id, false, false);
                    if !outcome.returned.is_empty() {
                        let slot = next_returns.entry(id).or_default();
                        for class in outcome.returned {
                            changed |= slot.insert(class);
                        }
                    }
                    for ((callee, position), classes) in outcome.arguments {
                        let slot = next_params.entry((callee, position)).or_default();
                        for class in classes {
                            changed |= slot.insert(class);
                        }
                    }
                    for (name, classes) in outcome.globals {
                        let slot = next_globals.entry(name).or_default();
                        for class in classes {
                            changed |= slot.insert(class);
                        }
                    }
                    for (name, keys) in outcome.tables {
                        let slot = next_tables.entry(name).or_default();
                        for (key, shape) in keys {
                            changed |= slot.entry(key).or_default().merge(&shape);
                        }
                    }
                }
                self.returns = next_returns;
                self.params = next_params;
                self.global_instances = next_globals;
                self.named_tables = next_tables;
                self.scan.rounds = round.saturating_add(1);
                if !changed {
                    break;
                }
                if round + 1 == MAX_INTERPROC_ROUNDS {
                    self.scan.refused_round_cap = true;
                }
            }
        }

        let returned_classes: BTreeSet<&str> = self
            .returns
            .values()
            .flat_map(|classes| classes.iter().map(String::as_str))
            .collect();
        self.scan.functions_with_returns = self.returns.values().filter(|s| !s.is_empty()).count();
        self.scan.return_summaries = self
            .returns
            .iter()
            .filter(|(_, classes)| !classes.is_empty())
            .map(|(id, classes)| ReturnSummary {
                function: self.program.label(*id, self.labels),
                classes: classes.iter().cloned().collect(),
            })
            .collect();
        self.scan.returned_classes = returned_classes.len();
        self.scan.parameter_slots = self.params.values().filter(|s| !s.is_empty()).count();
        self.scan.parameter_slots_unique = self.params.values().filter(|s| s.len() == 1).count();
        self.scan.parameter_slots_ambiguous = self.params.values().filter(|s| s.len() > 1).count();
        self.scan.global_instances = self
            .global_instances
            .iter()
            .filter(|(name, classes)| !classes.is_empty() && self.unique_write(name))
            .count();
        self.scan.global_instance_names = self
            .global_instances
            .iter()
            .filter(|(name, classes)| !classes.is_empty() && self.unique_write(name))
            .map(|(name, classes)| (name.clone(), classes.iter().cloned().collect()))
            .collect();

        // The final pass: the same flow, now recording what it sees.
        self.uses.clear();
        for id in self.program.ids().collect::<Vec<_>>() {
            let _ = self.run_proto(id, true, false);
        }
        let mut targets: Vec<(String, u32)> = self
            .call_targets
            .iter()
            .map(|(id, count)| (self.program.label(*id, self.labels), *count))
            .collect();
        targets.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        targets.truncate(20);
        self.scan.return_targets = targets;
    }

    fn unique_write(&self, name: &str) -> bool {
        self.global_writes.get(name).copied() == Some(1)
    }

    /// The classes a resolved call to `id` can return.
    fn returned_classes(&self, id: ProtoId) -> BTreeSet<String> {
        self.returns.get(&id).cloned().unwrap_or_default()
    }

    /// The classes reaching parameter `slot` of `id`.
    fn parameter_classes(&self, id: ProtoId, slot: usize) -> BTreeSet<String> {
        self.params.get(&(id, slot)).cloned().unwrap_or_default()
    }

    /// The prototype a global function name resolves to, when it resolves unambiguously.
    fn global_target(&self, name: &str) -> Option<ProtoId> {
        if !self.unique_write(name) {
            return None;
        }
        match self.global_fns.get(name) {
            Some(ids) if ids.len() == 1 => ids.iter().next().copied(),
            _ => None,
        }
    }

    /// One straight-line run of one function's code. With `record`, its member uses and its
    /// refusal counters are kept; without, only the summary and the call-site arguments matter.
    fn run_proto(&mut self, id: ProtoId, record: bool, collect_defs: bool) -> RunOutcome {
        let mut outcome = RunOutcome::default();
        let program = self.program;
        let Some(proto) = program.proto(id) else {
            return outcome;
        };
        let code = proto.code.as_slice();
        if code.is_empty() {
            return outcome;
        }
        let boundaries = segment_boundaries(code);
        let num_params = (proto.num_params.max(0) as usize).min(4096);
        let base = num_params
            .saturating_add(usize::from(proto.is_vararg))
            .min(4096);
        // A table is path-local until it is named: each run starts with no table identity, and
        // the identity sequence never repeats within a run.
        self.run_tables.clear();
        self.local_tables.clear();
        self.run_table_sequence = 0;
        self.current = id;
        // A parameter slot is only trusted while the function never writes it: a function that
        // assigns to its parameter can change it on one branch, and the flow does not carry a
        // token across a branch.
        let written_params = written_parameter_slots(code, num_params);
        let initial = |slot: usize| -> Token {
            if slot < num_params && !written_params.contains(&slot) {
                Token::Param { slot }
            } else {
                Token::Unknown
            }
        };
        let mut stack: Vec<Token> = (0..base).map(initial).collect();
        // A global written and read inside one straight run: `pMovie = X:new(); pMovie:m()`.
        // This needs no cross-chunk assumption at all - the assignment is the value the read
        // sees on this path - so it is followed even when another chunk also writes the name.
        // A segment boundary clears it, exactly as it clears the slots.
        let mut local_globals: BTreeMap<String, Token> = BTreeMap::new();

        for (at, &word) in code.iter().enumerate() {
            if boundaries.contains(&at) {
                // A segment boundary forgets every value but keeps the stack's depth, so slot
                // numbers keep meaning what the compiler meant. Parameters are re-seeded: their
                // identity does not change across a branch unless the function writes them.
                for (slot, cell) in stack.iter_mut().enumerate() {
                    *cell = initial(slot);
                }
                local_globals.clear();
                // A table's contents are only trusted along the path that wrote them; the named
                // tables' corpus-wide shape stays available through the fixed point.
                self.run_tables.clear();
                self.local_tables.clear();
            }
            match word & 0x3f {
                sf_lua::bcexec::OP_END => {}
                sf_lua::bcexec::OP_RETURN => {
                    let from = ((word >> 6) as usize).min(stack.len());
                    let values: Vec<Token> = stack.split_off(from);
                    for token in values {
                        if record {
                            self.note_return_outcome(&token, ReturnOutcome::Returned);
                            if matches!(token, Token::Table(_)) {
                                self.scan.tables_returned =
                                    self.scan.tables_returned.saturating_add(1);
                            }
                        }
                        self.collect_return(id, &token, &mut outcome);
                    }
                    stack.truncate(base);
                }
                sf_lua::bcexec::OP_CALL | sf_lua::bcexec::OP_TAILCALL => {
                    let a = ((word >> 15) as usize).min(stack.len());
                    let b = (word >> 6) & 0x1ff;
                    let func = stack.get(a).cloned().unwrap_or(Token::Unknown);
                    let arguments: Vec<Token> =
                        stack.iter().skip(a.saturating_add(1)).cloned().collect();
                    if record {
                        for token in &arguments {
                            if matches!(token, Token::Table(_)) {
                                self.scan.tables_passed = self.scan.tables_passed.saturating_add(1);
                            }
                        }
                    }
                    self.note_call_arguments(id, &func, &arguments, &mut outcome, record);
                    let results = self.results_of(func, b, record);
                    stack.truncate(a);
                    stack.extend(results);
                    if word & 0x3f == sf_lua::bcexec::OP_TAILCALL {
                        // The frame ends here; the code that follows belongs to another path.
                        stack.truncate(base);
                    }
                }
                sf_lua::bcexec::OP_PUSHNIL => {
                    let n = (word >> 6) as usize;
                    for _ in 0..n.min(4096) {
                        stack.push(Token::Unknown);
                    }
                }
                sf_lua::bcexec::OP_POP => {
                    let n = (word >> 6) as usize;
                    for _ in 0..n.min(4096) {
                        let token = stack.pop().unwrap_or(Token::Unknown);
                        if record {
                            self.note_return_outcome(&token, ReturnOutcome::Dropped);
                        }
                    }
                }
                sf_lua::bcexec::OP_PUSHINT => stack.push(Token::Int((word >> 6) as i64 - MAXARG_S)),
                sf_lua::bcexec::OP_PUSHNUM | sf_lua::bcexec::OP_PUSHNEGNUM => {
                    // A number constant is a key only when it is an integer: Lua 4.0's table
                    // keys compare by value, so `1` and `1.0` are the same key. A fractional
                    // constant is not a key this flow names.
                    let n = proto.knum.get((word >> 6) as usize).copied().unwrap_or(0.0);
                    let n = if word & 0x3f == sf_lua::bcexec::OP_PUSHNEGNUM {
                        -n
                    } else {
                        n
                    };
                    match integer_constant(n) {
                        Some(value) => stack.push(Token::Int(value)),
                        None => stack.push(Token::Unknown),
                    }
                }
                sf_lua::bcexec::OP_PUSHUPVALUE => stack.push(Token::Unknown),
                sf_lua::bcexec::OP_CREATETABLE => {
                    let id = self.run_table_sequence;
                    self.run_table_sequence = self.run_table_sequence.saturating_add(1);
                    if record {
                        self.scan.tables_created = self.scan.tables_created.saturating_add(1);
                    }
                    stack.push(Token::Table(TableId::Run(id)));
                }
                sf_lua::bcexec::OP_PUSHSTRING => {
                    let k = (word >> 6) as usize;
                    stack.push(Token::Str(const_name(proto, k)));
                }
                sf_lua::bcexec::OP_GETLOCAL => {
                    let l = (word >> 6) as usize;
                    let value = stack.get(l).cloned().unwrap_or(Token::Unknown);
                    stack.push(value);
                }
                sf_lua::bcexec::OP_GETGLOBAL => {
                    let k = (word >> 6) as usize;
                    let name = const_name(proto, k);
                    if let Some(value) = local_globals.get(&name) {
                        stack.push(value.clone());
                    } else if self.classes.contains(&name) {
                        stack.push(Token::Class(name));
                    } else if let Some(target) = self.global_target(&name) {
                        stack.push(Token::Closure(target));
                    } else if self.global_fns.contains_key(&name) {
                        // A name the corpus defines, but not unambiguously: refuse the call.
                        stack.push(Token::AmbiguousCall);
                    } else if self.named_table_names.contains(&name) {
                        stack.push(Token::Table(TableId::Named(name)));
                    } else if self.unique_write(&name) {
                        match self.global_instances.get(&name) {
                            Some(classes) if classes.len() == 1 => {
                                let class = classes.iter().next().cloned().unwrap_or_default();
                                stack.push(Token::Instance {
                                    class,
                                    boundary: Boundary::Global,
                                    bound: true,
                                });
                            }
                            Some(classes) if !classes.is_empty() => {
                                stack.push(Token::Candidates {
                                    classes: classes.clone(),
                                    boundary: Boundary::Global,
                                });
                            }
                            _ => stack.push(Token::Unknown),
                        }
                    } else {
                        stack.push(Token::Unknown);
                    }
                }
                op @ (sf_lua::bcexec::OP_GETDOTTED | sf_lua::bcexec::OP_PUSHSELF) => {
                    let k = (word >> 6) as usize;
                    let name = const_name(proto, k);
                    let base = stack.pop().unwrap_or(Token::Unknown);
                    let value = match &base {
                        Token::Table(table) => {
                            self.read_table(table, &TableKey::Str(name.clone()), record)
                        }
                        _ => self.index_token(
                            id,
                            base.clone(),
                            &name,
                            op == sf_lua::bcexec::OP_PUSHSELF,
                            record,
                        ),
                    };
                    stack.push(value);
                    if op == sf_lua::bcexec::OP_PUSHSELF {
                        // `obj:method` passes the receiver implicitly: the value and the receiver
                        // are both on the stack when the call runs.
                        stack.push(base);
                    }
                }
                sf_lua::bcexec::OP_GETTABLE => {
                    let key = stack.pop().unwrap_or(Token::Unknown);
                    let base = stack.pop().unwrap_or(Token::Unknown);
                    let value = match (&base, &key) {
                        (Token::Table(table), Token::Str(name)) => {
                            self.read_table(table, &TableKey::Str(name.clone()), record)
                        }
                        (Token::Table(table), Token::Int(n)) => {
                            self.read_table(table, &TableKey::Int(*n), record)
                        }
                        (Token::Table(_), _) => {
                            self.note_dynamic_table(record);
                            Token::Unknown
                        }
                        (Token::Instance { .. } | Token::Candidates { .. }, Token::Str(name)) => {
                            self.index_token(id, base.clone(), name, false, record)
                        }
                        (Token::Param { .. }, Token::Str(name)) => {
                            self.index_token(id, base.clone(), name, false, record)
                        }
                        (Token::Instance { .. } | Token::Candidates { .. }, _) => {
                            self.note_dynamic(record);
                            Token::Unknown
                        }
                        _ => {
                            self.note_index_base(base, record);
                            Token::Unknown
                        }
                    };
                    stack.push(value);
                }
                sf_lua::bcexec::OP_GETINDEXED => {
                    let slot = (word >> 6) as usize;
                    let base = stack.pop().unwrap_or(Token::Unknown);
                    let key = stack.get(slot).cloned().unwrap_or(Token::Unknown);
                    match (&base, literal_key(&key)) {
                        (Token::Table(table), Some(key)) => {
                            let value = self.read_table(table, &key, record);
                            stack.push(value);
                        }
                        (Token::Table(_), None) => {
                            self.note_dynamic_table(record);
                            stack.push(Token::Unknown);
                        }
                        (_, _) => {
                            if base.is_instance() || matches!(base, Token::Param { .. }) {
                                self.note_dynamic(record);
                                if record {
                                    self.note_return_outcome(&base, ReturnOutcome::Dropped);
                                }
                            } else {
                                self.note_index_base(base, record);
                            }
                            stack.push(Token::Unknown);
                        }
                    }
                }
                sf_lua::bcexec::OP_SETLOCAL => {
                    let l = (word >> 6) as usize;
                    let token = stack.pop().unwrap_or(Token::Unknown);
                    let token = match token {
                        Token::Instance {
                            class, boundary, ..
                        } => {
                            if record {
                                self.scan.local_bindings =
                                    self.scan.local_bindings.saturating_add(1);
                            }
                            Token::Instance {
                                class,
                                boundary,
                                bound: true,
                            }
                        }
                        other => other,
                    };
                    while stack.len() <= l && stack.len() < 4096 {
                        stack.push(Token::Unknown);
                    }
                    if let Some(cell) = stack.get_mut(l) {
                        *cell = token;
                    }
                }
                sf_lua::bcexec::OP_SETGLOBAL => {
                    let token = stack.pop().unwrap_or(Token::Unknown);
                    if record {
                        self.note_return_outcome(&token, ReturnOutcome::Global);
                    }
                    let name = const_name(proto, (word >> 6) as usize);
                    if matches!(token, Token::Table(_)) {
                        if record {
                            self.scan.tables_globalled =
                                self.scan.tables_globalled.saturating_add(1);
                        }
                        // On this path the name holds this table, whether or not the corpus
                        // creates it only once. A table created here and assigned to a name the
                        // corpus creates once takes that name's identity, so a later read of the
                        // name and a later store through it are the same table.
                        let stored = match &token {
                            Token::Table(TableId::Run(_))
                                if self.named_table_names.contains(&name) =>
                            {
                                Token::Table(TableId::Named(name.clone()))
                            }
                            other => other.clone(),
                        };
                        local_globals.insert(name.clone(), stored);
                        if collect_defs {
                            let slot = self.written_tables.entry(name.clone()).or_insert(0);
                            *slot = slot.saturating_add(1);
                        }
                    }
                    let classes = match &token {
                        Token::Instance { class, .. } => BTreeSet::from([class.clone()]),
                        Token::Candidates { classes, .. } => classes.clone(),
                        _ => BTreeSet::new(),
                    };
                    if !classes.is_empty() {
                        outcome
                            .globals
                            .entry(name.clone())
                            .or_default()
                            .extend(classes);
                        let stored = match &token {
                            Token::Instance { class, .. } => Token::Instance {
                                class: class.clone(),
                                boundary: Boundary::Global,
                                bound: true,
                            },
                            Token::Candidates { classes, .. } => Token::Candidates {
                                classes: classes.clone(),
                                boundary: Boundary::Global,
                            },
                            other => other.clone(),
                        };
                        local_globals.insert(name.clone(), stored);
                    }
                    if collect_defs {
                        *self.global_writes.entry(name.clone()).or_insert(0) += 1;
                        if let Token::Closure(target) = token {
                            self.global_fns.entry(name).or_default().insert(target);
                        }
                    }
                }
                sf_lua::bcexec::OP_SETTABLE => {
                    // The VM reads the table at `len - a`, the key next to it and the value on
                    // top, then truncates by `b`.
                    let a = (word >> 15) as usize;
                    let b = ((word >> 6) & 0x1ff) as usize;
                    let base_at = stack.len().saturating_sub(a);
                    let table = stack.get(base_at).cloned().unwrap_or(Token::Unknown);
                    let key = stack
                        .get(base_at.saturating_add(1))
                        .cloned()
                        .unwrap_or(Token::Unknown);
                    match &table {
                        Token::Table(id) => match literal_key(&key) {
                            Some(key) => {
                                let value = stack.last().cloned().unwrap_or(Token::Unknown);
                                self.store_table(
                                    id,
                                    &key,
                                    &value,
                                    StoreKind::Field,
                                    record,
                                    &mut outcome,
                                );
                            }
                            None => self.note_dynamic_store(record),
                        },
                        _ => match (&table, &key) {
                            (
                                Token::Instance {
                                    class, boundary, ..
                                },
                                Token::Str(name),
                            ) => {
                                self.record(class, name, UseKind::Write, *boundary, record);
                            }
                            _ => self.note_index_base(table, record),
                        },
                    }
                    if record {
                        if let Some(value) = stack.get(stack.len().saturating_sub(1)) {
                            self.note_return_outcome(value, ReturnOutcome::Tabled);
                        }
                    }
                    let keep = stack.len().saturating_sub(b);
                    stack.truncate(keep);
                }
                sf_lua::bcexec::OP_SETLIST => {
                    let a = (word >> 15) as usize;
                    let b = ((word >> 6) & 0x1ff) as usize;
                    let table_at = stack.len().saturating_sub(b.saturating_add(1));
                    let values = stack.split_off(table_at.saturating_add(1));
                    if record {
                        for token in &values {
                            self.note_return_outcome(token, ReturnOutcome::Tabled);
                        }
                    }
                    if b > 0 {
                        if let Some(Token::Table(id)) = stack.get(table_at).cloned() {
                            // A list constructor is a table with literal integer keys: the flush
                            // index is `A * LFIELDS_PER_FLUSH`, plus the position in the run.
                            let first = (a as i64).saturating_mul(64).saturating_add(1);
                            for (position, value) in values.iter().take(b).enumerate() {
                                let key = TableKey::Int(first.saturating_add(position as i64));
                                self.store_table(
                                    &id,
                                    &key,
                                    value,
                                    StoreKind::List,
                                    record,
                                    &mut outcome,
                                );
                            }
                        }
                    }
                }
                sf_lua::bcexec::OP_SETMAP => {
                    let n = ((word >> 6) as usize).min(4096);
                    let base = stack.len().saturating_sub(n.saturating_mul(2));
                    let table = if base > 0 {
                        stack.get(base - 1).cloned()
                    } else {
                        None
                    };
                    let store = match table {
                        Some(Token::Table(id)) => Some(id),
                        _ => None,
                    };
                    for position in 0..n.min(4096) {
                        let key_at = base.saturating_add(position.saturating_mul(2));
                        let value_at = key_at.saturating_add(1);
                        let key = stack.get(key_at).cloned().unwrap_or(Token::Unknown);
                        let value = stack.get(value_at).cloned().unwrap_or(Token::Unknown);
                        if let Some(id) = &store {
                            if let Token::Str(name) = &key {
                                let key = TableKey::Str(name.clone());
                                self.store_table(
                                    id,
                                    &key,
                                    &value,
                                    StoreKind::Map,
                                    record,
                                    &mut outcome,
                                );
                            } else {
                                self.note_dynamic_store(record);
                            }
                        }
                        if record {
                            self.note_return_outcome(&value, ReturnOutcome::Tabled);
                        }
                    }
                    let keep = stack.len().saturating_sub(n.saturating_mul(2));
                    stack.truncate(keep);
                }
                op @ (sf_lua::bcexec::OP_ADD
                | sf_lua::bcexec::OP_SUB
                | sf_lua::bcexec::OP_MULT
                | sf_lua::bcexec::OP_DIV
                | sf_lua::bcexec::OP_POW
                | sf_lua::bcexec::OP_JMPNE
                | sf_lua::bcexec::OP_JMPEQ
                | sf_lua::bcexec::OP_JMPLT
                | sf_lua::bcexec::OP_JMPLE
                | sf_lua::bcexec::OP_JMPGT
                | sf_lua::bcexec::OP_JMPGE) => {
                    let right = stack.pop().unwrap_or(Token::Unknown);
                    let left = stack.pop().unwrap_or(Token::Unknown);
                    if record {
                        self.note_return_outcome(&left, ReturnOutcome::Dropped);
                        self.note_return_outcome(&right, ReturnOutcome::Dropped);
                        self.note_value(left.clone(), true);
                        self.note_value(right, true);
                    }
                    let arithmetic = matches!(
                        op,
                        sf_lua::bcexec::OP_ADD
                            | sf_lua::bcexec::OP_SUB
                            | sf_lua::bcexec::OP_MULT
                            | sf_lua::bcexec::OP_DIV
                            | sf_lua::bcexec::OP_POW
                    );
                    if arithmetic {
                        stack.push(Token::Unknown);
                    }
                }
                sf_lua::bcexec::OP_ADDI => {
                    let token = stack.pop().unwrap_or(Token::Unknown);
                    if record {
                        self.note_return_outcome(&token, ReturnOutcome::Dropped);
                        self.note_value(token, true);
                    }
                    stack.push(Token::Unknown);
                }
                sf_lua::bcexec::OP_CONCAT => {
                    let n = (word >> 6) as usize;
                    for _ in 0..n.min(4096) {
                        let token = stack.pop().unwrap_or(Token::Unknown);
                        if record {
                            self.note_return_outcome(&token, ReturnOutcome::Dropped);
                            self.note_value(token, true);
                        }
                    }
                    stack.push(Token::Unknown);
                }
                sf_lua::bcexec::OP_MINUS | sf_lua::bcexec::OP_NOT => {
                    let token = stack.pop().unwrap_or(Token::Unknown);
                    if record {
                        self.note_return_outcome(&token, ReturnOutcome::Dropped);
                        self.note_value(token, true);
                    }
                    stack.push(Token::Unknown);
                }
                sf_lua::bcexec::OP_JMPT | sf_lua::bcexec::OP_JMPF => {
                    let token = stack.pop().unwrap_or(Token::Unknown);
                    if record {
                        self.note_return_outcome(&token, ReturnOutcome::Dropped);
                        self.note_value(token, true);
                    }
                }
                sf_lua::bcexec::OP_CLOSURE => {
                    let a = word >> 15;
                    let b = ((word >> 6) & 0x1ff) as usize;
                    for _ in 0..b.min(4096) {
                        stack.pop();
                    }
                    match self.program.child(id, a) {
                        Some(child) => stack.push(Token::Closure(child)),
                        None => stack.push(Token::Unknown),
                    }
                }
                sf_lua::bcexec::OP_JMPONT | sf_lua::bcexec::OP_JMPONF => {
                    stack.pop();
                }
                sf_lua::bcexec::OP_FORPREP | sf_lua::bcexec::OP_LFORPREP => {
                    if word & 0x3f == sf_lua::bcexec::OP_LFORPREP {
                        stack.push(Token::Unknown);
                        stack.push(Token::Unknown);
                    }
                }
                sf_lua::bcexec::OP_FORLOOP | sf_lua::bcexec::OP_LFORLOOP => {
                    let keep = stack.len().saturating_sub(3);
                    stack.truncate(keep);
                }
                sf_lua::bcexec::OP_JMP | sf_lua::bcexec::OP_PUSHNILJMP => {}
                _ => {}
            }
        }
        outcome
    }

    /// Add what one returned token can hand back to the function's summary.
    fn collect_return(&mut self, id: ProtoId, token: &Token, outcome: &mut RunOutcome) {
        match token {
            Token::Instance { class, .. } => {
                outcome.returned.insert(class.clone());
            }
            Token::Candidates { classes, .. } => {
                outcome.returned.extend(classes.iter().cloned());
            }
            Token::Param { slot } => {
                let classes = self.parameter_classes(id, *slot);
                outcome.returned.extend(classes);
            }
            _ => {}
        }
    }

    /// Record where a returned-instance token goes when nothing follows it.
    fn note_return_outcome(&mut self, token: &Token, outcome: ReturnOutcome) {
        let returned = matches!(
            token,
            Token::Instance {
                boundary: Boundary::Returned,
                ..
            } | Token::Candidates {
                boundary: Boundary::Returned,
                ..
            }
        );
        if !returned {
            return;
        }
        match outcome {
            ReturnOutcome::Passed => {
                self.scan.return_passed = self.scan.return_passed.saturating_add(1)
            }
            ReturnOutcome::Tabled => {
                self.scan.return_tabled = self.scan.return_tabled.saturating_add(1)
            }
            ReturnOutcome::Global => {
                self.scan.return_global = self.scan.return_global.saturating_add(1)
            }
            ReturnOutcome::Returned => {
                self.scan.return_returned = self.scan.return_returned.saturating_add(1)
            }
            ReturnOutcome::Dropped => {
                self.scan.return_dropped = self.scan.return_dropped.saturating_add(1)
            }
        }
    }

    /// Record the classes each argument carries for a resolved callee.
    fn note_call_arguments(
        &mut self,
        id: ProtoId,
        func: &Token,
        arguments: &[Token],
        outcome: &mut RunOutcome,
        record: bool,
    ) {
        let callee = match func {
            Token::Closure(target) => *target,
            Token::AmbiguousCall => {
                if record {
                    self.scan.ambiguous_calls = self.scan.ambiguous_calls.saturating_add(1);
                    for token in arguments {
                        self.note_return_outcome(token, ReturnOutcome::Passed);
                    }
                }
                return;
            }
            _ => {
                if record {
                    // The callee is not a function this flow resolved (a host function, a
                    // method, a value): a returned instance handed to it leaves the flow here.
                    for token in arguments {
                        self.note_return_outcome(token, ReturnOutcome::Passed);
                    }
                }
                return;
            }
        };
        if record {
            self.scan.calls_resolved = self.scan.calls_resolved.saturating_add(1);
        }
        for (position, token) in arguments.iter().enumerate() {
            let classes = instance_classes(self, id, token);
            if classes.is_empty() {
                continue;
            }
            let slot = outcome.arguments.entry((callee, position)).or_default();
            slot.extend(classes);
        }
    }

    /// The value an index of `base` produces; a member token when the base is an instance.
    fn index_token(
        &mut self,
        id: ProtoId,
        base: Token,
        name: &str,
        method: bool,
        record: bool,
    ) -> Token {
        match base {
            Token::Instance {
                class,
                boundary,
                bound,
            } => {
                if !bound && record {
                    self.scan.direct_chains = self.scan.direct_chains.saturating_add(1);
                }
                if record && boundary == Boundary::Returned {
                    self.scan.return_indexed = self.scan.return_indexed.saturating_add(1);
                }
                Token::Member {
                    class,
                    name: name.to_string(),
                    method,
                    boundary,
                }
            }
            Token::Candidates { classes, boundary } => {
                if classes.len() == 1 {
                    if record && boundary == Boundary::Returned {
                        self.scan.return_indexed = self.scan.return_indexed.saturating_add(1);
                    }
                    if let Some(class) = classes.into_iter().next() {
                        Token::Member {
                            class,
                            name: name.to_string(),
                            method,
                            boundary,
                        }
                    } else {
                        Token::Unknown
                    }
                } else {
                    if record {
                        self.scan.ambiguous_indexes = self.scan.ambiguous_indexes.saturating_add(1);
                    }
                    Token::Unknown
                }
            }
            Token::Param { slot } => {
                let classes = self.parameter_classes(id, slot);
                match classes.len() {
                    0 => {
                        if record {
                            self.scan.unresolved_parameter_indexes =
                                self.scan.unresolved_parameter_indexes.saturating_add(1);
                        }
                        Token::Unknown
                    }
                    1 => match classes.into_iter().next() {
                        Some(class) => {
                            if record {
                                self.scan.parameter_tokens =
                                    self.scan.parameter_tokens.saturating_add(1);
                            }
                            Token::Member {
                                class,
                                name: name.to_string(),
                                method,
                                boundary: Boundary::Parameter,
                            }
                        }
                        None => Token::Unknown,
                    },
                    _ => {
                        if record {
                            self.scan.ambiguous_indexes =
                                self.scan.ambiguous_indexes.saturating_add(1);
                        }
                        Token::Unknown
                    }
                }
            }
            Token::Class(class) => {
                if name == "new" {
                    Token::Ctor(class)
                } else {
                    Token::Unknown
                }
            }
            other => {
                self.note_index_base(other, record);
                Token::Unknown
            }
        }
    }

    /// The result tokens of a call.
    fn results_of(&mut self, func: Token, b: u32, record: bool) -> Vec<Token> {
        match func {
            Token::Ctor(class) => {
                if record {
                    self.scan.constructors = self.scan.constructors.saturating_add(1);
                }
                if b == 0 {
                    // The result is discarded; nothing to follow.
                    return Vec::new();
                }
                results_from_classes(BTreeSet::from([class]), Boundary::Direct, b)
            }
            Token::Closure(target) => {
                let classes = self.returned_classes(target);
                if classes.is_empty() {
                    return results(b);
                }
                if record && b != 0 {
                    self.scan.return_tokens = self.scan.return_tokens.saturating_add(1);
                    let slot = self.call_targets.entry(target).or_insert(0u32);
                    *slot = slot.saturating_add(1);
                }
                results_from_classes(classes, Boundary::Returned, b)
            }
            Token::Member {
                class,
                name,
                method,
                boundary,
            } => {
                self.record(&class, &name, UseKind::Call { method }, boundary, record);
                results(b)
            }
            _ => results(b),
        }
    }

    /// Note a token consumed as a base of an index that is not an instance.
    fn note_index_base(&mut self, token: Token, record: bool) {
        match token {
            Token::Member {
                class,
                name,
                boundary,
                ..
            } => self.record(&class, &name, UseKind::Index, boundary, record),
            Token::Candidates { .. } if record => {
                self.scan.ambiguous_indexes = self.scan.ambiguous_indexes.saturating_add(1);
            }
            _ => {}
        }
    }
    fn note_dynamic(&mut self, record: bool) {
        if record {
            self.scan.dynamic_indexes = self.scan.dynamic_indexes.saturating_add(1);
        }
    }

    /// Note a token consumed as a plain value: a member use, anywhere.
    fn note_value(&mut self, token: Token, record: bool) {
        if !record {
            return;
        }
        if let Token::Member {
            class,
            name,
            boundary: carried,
            ..
        } = token
        {
            self.record(&class, &name, UseKind::Value, carried, true);
        }
    }

    fn record(
        &mut self,
        class: &str,
        name: &str,
        use_kind: UseKind,
        boundary: Boundary,
        keep: bool,
    ) {
        if !keep {
            return;
        }
        if boundary.is_table_boundary() {
            self.record_table(class, name, use_kind, boundary);
            return;
        }
        let slot = self
            .uses
            .entry((class.to_string(), name.to_string()))
            .or_default();
        match use_kind {
            UseKind::Call { method } => {
                slot.uses.calls = slot.uses.calls.saturating_add(1);
                if method {
                    slot.uses.method_calls = slot.uses.method_calls.saturating_add(1);
                }
            }
            UseKind::Index => slot.uses.indexes = slot.uses.indexes.saturating_add(1),
            UseKind::Value => slot.uses.values = slot.uses.values.saturating_add(1),
            UseKind::Write => slot.uses.writes = slot.uses.writes.saturating_add(1),
        }
        match boundary {
            Boundary::Direct => {}
            Boundary::Returned => slot.via_return = slot.via_return.saturating_add(1),
            Boundary::Parameter => slot.via_parameter = slot.via_parameter.saturating_add(1),
            Boundary::Global => slot.via_global = slot.via_global.saturating_add(1),
            Boundary::Table | Boundary::NamedTable => {}
        }
        match boundary {
            Boundary::Direct => {}
            Boundary::Returned => {
                self.scan.uses_via_return = self.scan.uses_via_return.saturating_add(1)
            }
            Boundary::Parameter => {
                self.scan.uses_via_parameter = self.scan.uses_via_parameter.saturating_add(1)
            }
            Boundary::Global => {
                self.scan.uses_via_global = self.scan.uses_via_global.saturating_add(1)
            }
            Boundary::Table | Boundary::NamedTable => {}
        }
    }

    /// Record one member use reached through a constant-keyed table. Kept in its own map so the
    /// two earlier layers' entries and counts cannot change when this layer is added.
    fn record_table(&mut self, class: &str, name: &str, use_kind: UseKind, boundary: Boundary) {
        let slot = self
            .table_uses
            .entry((class.to_string(), name.to_string()))
            .or_default();
        match use_kind {
            UseKind::Call { method } => {
                slot.uses.calls = slot.uses.calls.saturating_add(1);
                if method {
                    slot.uses.method_calls = slot.uses.method_calls.saturating_add(1);
                }
            }
            UseKind::Index => slot.uses.indexes = slot.uses.indexes.saturating_add(1),
            UseKind::Value => slot.uses.values = slot.uses.values.saturating_add(1),
            UseKind::Write => slot.uses.writes = slot.uses.writes.saturating_add(1),
        }
        match boundary {
            Boundary::Table => {
                slot.via_run = slot.via_run.saturating_add(1);
                self.scan.table_uses_run = self.scan.table_uses_run.saturating_add(1);
            }
            Boundary::NamedTable => {
                slot.via_named = slot.via_named.saturating_add(1);
                self.scan.table_uses_named = self.scan.table_uses_named.saturating_add(1);
            }
            _ => {}
        }
    }

    /// Read one literal key of a followed table: the instance the corpus can have stored there.
    fn read_table(&mut self, id: &TableId, key: &TableKey, record: bool) -> Token {
        let named = matches!(id, TableId::Named(_));
        let shape = match id {
            TableId::Run(id) => self.run_tables.get(id).and_then(|keys| keys.get(key)),
            TableId::Named(name) => self
                .local_tables
                .get(name)
                .and_then(|keys| keys.get(key))
                .or_else(|| self.named_tables.get(name).and_then(|keys| keys.get(key))),
        }
        .cloned();
        if record {
            self.scan.table_reads = self.scan.table_reads.saturating_add(1);
            let slot = if named {
                &mut self.scan.table_reads_named
            } else {
                &mut self.scan.table_reads_run
            };
            *slot = slot.saturating_add(1);
        }
        let Some(shape) = shape else {
            if record {
                self.scan.table_reads_empty = self.scan.table_reads_empty.saturating_add(1);
                self.note_table_read("empty", key, named);
            }
            return Token::Unknown;
        };
        if shape.other > 0 {
            if record {
                self.scan.table_reads_unstable = self.scan.table_reads_unstable.saturating_add(1);
                self.note_table_read("unstable", key, named);
            }
            return Token::Unknown;
        }
        let boundary = if named {
            Boundary::NamedTable
        } else {
            Boundary::Table
        };
        match shape.classes.len() {
            1 => match shape.classes.iter().next() {
                Some(class) => {
                    if record {
                        self.note_table_read("resolved", key, named);
                    }
                    Token::Instance {
                        class: class.clone(),
                        boundary,
                        bound: true,
                    }
                }
                None => Token::Unknown,
            },
            0 => {
                if record {
                    self.scan.table_reads_empty = self.scan.table_reads_empty.saturating_add(1);
                    self.note_table_read("empty", key, named);
                }
                Token::Unknown
            }
            _ => {
                if record {
                    self.scan.table_reads_ambiguous =
                        self.scan.table_reads_ambiguous.saturating_add(1);
                    self.note_table_read("ambiguous", key, named);
                }
                Token::Candidates {
                    classes: shape.classes.clone(),
                    boundary,
                }
            }
        }
    }

    /// Keep one followed-table read for the report, bounded at [`MAX_TABLE_READ_NOTES`].
    fn note_table_read(&mut self, outcome: &str, key: &TableKey, named: bool) {
        if self.scan.table_read_notes.len() >= MAX_TABLE_READ_NOTES {
            return;
        }
        let label = self.program.label(self.current, self.labels);
        let kind = if named { "named" } else { "run" };
        self.scan.table_read_notes.push((
            label,
            format!("{kind} {}", key.word()),
            outcome.to_string(),
        ));
    }

    /// Note one literal-key store into a followed table.
    fn store_table(
        &mut self,
        id: &TableId,
        key: &TableKey,
        value: &Token,
        kind: StoreKind,
        record: bool,
        outcome: &mut RunOutcome,
    ) {
        let mut shape = TableShape::default();
        match value {
            Token::Instance { class, .. } => {
                shape.classes.insert(class.clone());
            }
            Token::Candidates { classes, .. } => {
                shape.classes.extend(classes.iter().cloned());
            }
            Token::Table(_) => {
                if record {
                    self.scan.nested_table_stores = self.scan.nested_table_stores.saturating_add(1);
                }
                shape.other = 1;
            }
            _ => shape.other = 1,
        }
        if record {
            if shape.other > 0 {
                self.scan.table_non_instance_stores =
                    self.scan.table_non_instance_stores.saturating_add(1);
            } else {
                match kind {
                    StoreKind::Field => {
                        self.scan.table_stores_settable =
                            self.scan.table_stores_settable.saturating_add(1)
                    }
                    StoreKind::List => {
                        self.scan.table_stores_setlist =
                            self.scan.table_stores_setlist.saturating_add(1)
                    }
                    StoreKind::Map => {
                        self.scan.table_stores_setmap =
                            self.scan.table_stores_setmap.saturating_add(1)
                    }
                }
                if matches!(id, TableId::Run(_)) {
                    self.scan.run_table_stores = self.scan.run_table_stores.saturating_add(1);
                } else {
                    self.scan.named_table_stores = self.scan.named_table_stores.saturating_add(1);
                }
            }
        }
        match id {
            TableId::Run(id) => {
                // A straight run has one order: the last store before the read is the value on
                // this path, so the key is replaced rather than merged. A segment boundary
                // clears the map, so a store from before a branch is never carried across it.
                self.run_tables
                    .entry(*id)
                    .or_default()
                    .insert(key.clone(), shape);
            }
            TableId::Named(name) => {
                // On this path the same holds for the overlay; the corpus-wide map (which the
                // fixed point merges) is what must stay order-free.
                self.local_tables
                    .entry(name.clone())
                    .or_default()
                    .insert(key.clone(), shape.clone());
                let keys = outcome.tables.entry(name.clone()).or_default();
                keys.entry(key.clone()).or_default().merge(&shape);
            }
        }
    }

    /// Note an index of a followed table by a key the flow cannot name.
    fn note_dynamic_table(&mut self, record: bool) {
        if record {
            self.scan.table_dynamic_keys = self.scan.table_dynamic_keys.saturating_add(1);
        }
    }

    /// Note a store into a followed table by a key the flow cannot name.
    fn note_dynamic_store(&mut self, record: bool) {
        if record {
            self.scan.table_dynamic_stores = self.scan.table_dynamic_stores.saturating_add(1);
        }
    }
}

/// The classes a token can carry, resolving a parameter through the fixed point.
fn instance_classes(analyzer: &Analyzer<'_>, id: ProtoId, token: &Token) -> BTreeSet<String> {
    match token {
        Token::Instance { class, .. } => BTreeSet::from([class.clone()]),
        Token::Candidates { classes, .. } => classes.clone(),
        Token::Param { slot } => analyzer.parameter_classes(id, *slot),
        _ => BTreeSet::new(),
    }
}

/// The result tokens a call leaves for a value that is an instance of one of `classes`.
fn results_from_classes(classes: BTreeSet<String>, boundary: Boundary, b: u32) -> Vec<Token> {
    if b == 0 {
        return Vec::new();
    }
    let n = if b == sf_lua::bcexec::MULT_RET {
        1
    } else {
        (b as usize).min(64)
    };
    let first = if classes.len() == 1 {
        classes
            .into_iter()
            .next()
            .map(|class| Token::Instance {
                class,
                boundary,
                bound: false,
            })
            .unwrap_or(Token::Unknown)
    } else {
        Token::Candidates { classes, boundary }
    };
    let mut out = Vec::with_capacity(n);
    out.push(first);
    for _ in 1..n {
        out.push(Token::Unknown);
    }
    out
}

/// The number of result tokens a call with `b` result slots leaves.
fn results(b: u32) -> Vec<Token> {
    if b == 0 {
        return Vec::new();
    }
    let n = if b == sf_lua::bcexec::MULT_RET {
        1
    } else {
        (b as usize).min(64)
    };
    vec![Token::Unknown; n]
}

/// The parameter slots a function assigns to anywhere in its code: the flow does not trust such a
/// parameter across a branch, because one path may have replaced it.
fn written_parameter_slots(code: &[u32], num_params: usize) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    for &word in code {
        if word & 0x3f == sf_lua::bcexec::OP_SETLOCAL {
            let slot = (word >> 6) as usize;
            if slot < num_params {
                out.insert(slot);
            }
        }
    }
    out
}

/// The instruction indices at which a fresh flow segment starts: the first instruction, the
/// instruction after every jump, and every jump target. Bounded by the code length.
fn segment_boundaries(code: &[u32]) -> BTreeSet<usize> {
    let mut out: BTreeSet<usize> = BTreeSet::new();
    out.insert(0);
    let len = code.len();
    for (at, &word) in code.iter().enumerate() {
        let jumps = matches!(
            word & 0x3f,
            sf_lua::bcexec::OP_JMPNE
                | sf_lua::bcexec::OP_JMPEQ
                | sf_lua::bcexec::OP_JMPLT
                | sf_lua::bcexec::OP_JMPLE
                | sf_lua::bcexec::OP_JMPGT
                | sf_lua::bcexec::OP_JMPGE
                | sf_lua::bcexec::OP_JMPT
                | sf_lua::bcexec::OP_JMPF
                | sf_lua::bcexec::OP_JMPONT
                | sf_lua::bcexec::OP_JMPONF
                | sf_lua::bcexec::OP_JMP
                | sf_lua::bcexec::OP_PUSHNILJMP
                | sf_lua::bcexec::OP_RETURN
                | sf_lua::bcexec::OP_TAILCALL
                | sf_lua::bcexec::OP_FORPREP
                | sf_lua::bcexec::OP_FORLOOP
                | sf_lua::bcexec::OP_LFORPREP
                | sf_lua::bcexec::OP_LFORLOOP
        );
        if !jumps {
            continue;
        }
        out.insert(at.saturating_add(1).min(len));
        // The VM's signed argument, kept in sync with `bcexec`'s `arg_s`.
        let delta = (word >> 6) as i64 - MAXARG_S;
        let target = at as i64 + delta;
        if target >= 0 {
            out.insert((target as usize).min(len));
        }
    }
    out
}

/// The string constant at `k`, or the empty string when the constant is absent.
fn const_name(proto: &sf_lua::BcProto, k: usize) -> String {
    match proto.kstr.get(k).and_then(|s| s.clone()) {
        Some(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        None => String::new(),
    }
}

/// A number constant that is exactly an integer, in the range Lua 4.0's table keys can express
/// without losing a bit.
fn integer_constant(n: f64) -> Option<i64> {
    const LIMIT: f64 = 9_007_199_254_740_992.0;
    if n.is_finite() && n.fract() == 0.0 && n.abs() <= LIMIT {
        Some(n as i64)
    } else {
        None
    }
}

/// The literal key a token names, if it is one. A `Str` is a string constant; an `Int` is an
/// integer constant or a `SETLIST` position. Every other token is a runtime key.
fn literal_key(token: &Token) -> Option<TableKey> {
    match token {
        Token::Str(name) => Some(TableKey::Str(name.clone())),
        Token::Int(n) => Some(TableKey::Int(*n)),
        _ => None,
    }
}

/// Derive the interprocedural instance surface from the compiled chunks.
///
/// `classes` are the global spellings whose class table has a measured `new` member. `chunks` are
/// `case-folded stored path -> bytes`; the path is used only in an undump error this function does
/// not keep.
pub fn derive(classes: &BTreeSet<String>, chunks: &[(String, Vec<u8>)]) -> InterprocScan {
    let mut roots: Vec<sf_lua::BcProto> = Vec::with_capacity(chunks.len());
    let mut labels: Vec<String> = Vec::with_capacity(chunks.len());
    let mut load_failures = 0usize;
    for (key, bytes) in chunks {
        match sf_lua::undump(&format!("pak `{key}'"), bytes) {
            Ok(proto) => {
                roots.push(proto);
                labels.push(key.clone());
            }
            Err(_) => load_failures = load_failures.saturating_add(1),
        }
    }
    let mut scan = derive_labeled(classes, roots, &labels);
    scan.chunks = chunks.len();
    scan.load_failures = load_failures;
    scan
}

/// [`derive`] over already-undumped prototypes: the entry point unit tests use, so a hand-built
/// two-function program exercises the same fixed point as the corpus.
pub fn derive_from_protos(
    classes: &BTreeSet<String>,
    roots: Vec<sf_lua::BcProto>,
) -> InterprocScan {
    derive_labeled(classes, roots, &[])
}

/// [`derive_from_protos`] with a label per root, used by [`derive`] to name a returning function.
pub fn derive_labeled(
    classes: &BTreeSet<String>,
    roots: Vec<sf_lua::BcProto>,
    labels: &[String],
) -> InterprocScan {
    let program = Program::build(roots);
    let mut analyzer = Analyzer::new(&program, classes, labels);
    analyzer.scan.classes = classes.len();
    analyzer.scan.chunks = program.roots.len();
    analyzer.run();
    finish(analyzer)
}

/// Turn the recorded uses into the surface entries, excluding what the local flow already carries.
fn finish(analyzer: Analyzer<'_>) -> InterprocScan {
    let Analyzer {
        uses,
        table_uses,
        mut scan,
        ..
    } = analyzer;
    let mut classes_with_members: BTreeSet<String> = BTreeSet::new();
    for ((class, name), uses) in uses {
        if uses.uses.writes > 0 {
            scan.written = scan.written.saturating_add(1);
            continue;
        }
        if !uses.uses.has_use() {
            continue;
        }
        if uses.via_return == 0 && uses.via_parameter == 0 && uses.via_global == 0 {
            // A use that crossed no boundary cannot appear here: the local flow would have it.
            // Keep the instrument honest rather than silently attributing it.
            continue;
        }
        if crate::instance_surface_table::find_member(&class, &name).is_some() {
            // The local flow already measured it; the two layers are kept apart so a census can
            // attribute a difference to this one.
            scan.local_overlap = scan.local_overlap.saturating_add(1);
            continue;
        }
        let (shape, _) = shape_for(uses.uses);
        match shape {
            MemberShape::Method => scan.methods = scan.methods.saturating_add(1),
            MemberShape::Function => scan.functions = scan.functions.saturating_add(1),
            MemberShape::Table => scan.tables = scan.tables.saturating_add(1),
            MemberShape::Scalar => scan.scalars = scan.scalars.saturating_add(1),
        }
        if uses.uses.calls > 0 && uses.uses.indexes > 0 {
            scan.mixed = scan.mixed.saturating_add(1);
        }
        let evidence = match (
            uses.via_return > 0,
            uses.via_parameter > 0,
            uses.via_global > 0,
        ) {
            (true, true, true) => "return+parameter+global",
            (true, true, false) => "return+parameter",
            (true, false, true) => "return+global",
            (false, true, true) => "parameter+global",
            (true, false, false) => "return",
            (false, true, false) => "parameter",
            (false, false, true) => "global",
            (false, false, false) => "flow",
        };
        let register = crate::surface::find_method(&class, &name).map(|entry| entry.address);
        if register.is_some() {
            scan.registered = scan.registered.saturating_add(1);
        }
        let corroborated_by_class_member =
            crate::member_surface_table::find_member(&class, &name).is_some();
        let corroborated_by_register = register.is_some();
        let corroborated_by_register_spelling = crate::surface::SURFACE
            .iter()
            .any(|entry| entry.name.as_bytes() == name.as_bytes());
        if corroborated_by_class_member {
            scan.corroborated_by_class_member = scan.corroborated_by_class_member.saturating_add(1);
        }
        if corroborated_by_register {
            scan.corroborated_by_register = scan.corroborated_by_register.saturating_add(1);
        }
        if corroborated_by_register_spelling {
            scan.corroborated_by_register_spelling =
                scan.corroborated_by_register_spelling.saturating_add(1);
        }
        if corroborated_by_class_member
            || corroborated_by_register
            || corroborated_by_register_spelling
        {
            scan.corroborated = scan.corroborated.saturating_add(1);
        }
        classes_with_members.insert(class.clone());
        scan.entries.push(DerivedInterproc {
            entry: DerivedInstance {
                class,
                name,
                shape,
                evidence,
                reads: uses
                    .uses
                    .calls
                    .saturating_add(uses.uses.indexes)
                    .saturating_add(uses.uses.values),
                calls: uses.uses.calls,
                method_calls: uses.uses.method_calls,
                indexes: uses.uses.indexes,
                values: uses.uses.values,
                register,
            },
            via_return: uses.via_return,
            via_parameter: uses.via_parameter,
            via_global: uses.via_global,
            corroborated_by_class_member,
            corroborated_by_register,
            corroborated_by_register_spelling,
        });
    }
    scan.entries
        .sort_by(|a, b| (&a.entry.class, &a.entry.name).cmp(&(&b.entry.class, &b.entry.name)));
    scan.classes_with_members = classes_with_members.len();
    scan.names = scan
        .entries
        .iter()
        .map(|entry| entry.entry.name.as_str())
        .collect::<BTreeSet<&str>>()
        .len();

    // The table layer, kept apart from both earlier ones: a member either layer already carries
    // is not repeated here (and is counted, so the exclusion is visible).
    let mut table_classes: BTreeSet<String> = BTreeSet::new();
    for ((class, name), uses) in table_uses {
        if uses.uses.writes > 0 {
            scan.table_written = scan.table_written.saturating_add(1);
            continue;
        }
        if !uses.uses.has_use() {
            continue;
        }
        if uses.via_run == 0 && uses.via_named == 0 {
            continue;
        }
        if crate::instance_surface_table::find_member(&class, &name).is_some() {
            scan.table_local_overlap = scan.table_local_overlap.saturating_add(1);
            continue;
        }
        if scan
            .entries
            .iter()
            .any(|entry| entry.entry.class == class && entry.entry.name == name)
        {
            scan.table_interproc_overlap = scan.table_interproc_overlap.saturating_add(1);
            continue;
        }
        let (shape, _) = shape_for(uses.uses);
        match shape {
            MemberShape::Method => scan.table_methods = scan.table_methods.saturating_add(1),
            MemberShape::Function => scan.table_functions = scan.table_functions.saturating_add(1),
            MemberShape::Table => scan.table_tables = scan.table_tables.saturating_add(1),
            MemberShape::Scalar => scan.table_scalars = scan.table_scalars.saturating_add(1),
        }
        if uses.uses.calls > 0 && uses.uses.indexes > 0 {
            scan.table_mixed = scan.table_mixed.saturating_add(1);
        }
        let evidence = match (uses.via_run > 0, uses.via_named > 0) {
            (true, true) => "table+table-global",
            (true, false) => "table",
            (false, true) => "table-global",
            (false, false) => "flow",
        };
        let register = crate::surface::find_method(&class, &name).map(|entry| entry.address);
        let corroborated_by_class_member =
            crate::member_surface_table::find_member(&class, &name).is_some();
        let corroborated_by_register = register.is_some();
        let corroborated_by_register_spelling = crate::surface::SURFACE
            .iter()
            .any(|entry| entry.name.as_bytes() == name.as_bytes());
        if corroborated_by_class_member {
            scan.table_corroborated_by_class_member =
                scan.table_corroborated_by_class_member.saturating_add(1);
        }
        if corroborated_by_register {
            scan.table_corroborated_by_register =
                scan.table_corroborated_by_register.saturating_add(1);
        }
        if corroborated_by_register_spelling {
            scan.table_corroborated_by_register_spelling = scan
                .table_corroborated_by_register_spelling
                .saturating_add(1);
        }
        if corroborated_by_class_member
            || corroborated_by_register
            || corroborated_by_register_spelling
        {
            scan.table_corroborated = scan.table_corroborated.saturating_add(1);
        }
        table_classes.insert(class.clone());
        scan.table_entries.push(DerivedTable {
            entry: DerivedInstance {
                class,
                name,
                shape,
                evidence,
                reads: uses
                    .uses
                    .calls
                    .saturating_add(uses.uses.indexes)
                    .saturating_add(uses.uses.values),
                calls: uses.uses.calls,
                method_calls: uses.uses.method_calls,
                indexes: uses.uses.indexes,
                values: uses.uses.values,
                register,
            },
            via_run: uses.via_run,
            via_named: uses.via_named,
            corroborated_by_class_member,
            corroborated_by_register,
            corroborated_by_register_spelling,
        });
    }
    scan.table_entries
        .sort_by(|a, b| (&a.entry.class, &a.entry.name).cmp(&(&b.entry.class, &b.entry.name)));
    scan.table_count = scan.table_entries.len();
    scan.table_classes_with_members = table_classes.len();
    scan.table_names = scan
        .table_entries
        .iter()
        .map(|entry| entry.entry.name.as_str())
        .collect::<BTreeSet<&str>>()
        .len();
    scan
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    fn word(op: u32, a: u32, b: u32) -> u32 {
        (op & 0x3f) | (b << 6) | (a << 15)
    }

    fn proto(
        code: Vec<u32>,
        kstr: &[&str],
        num_params: i32,
        kproto: Vec<sf_lua::BcProto>,
    ) -> sf_lua::BcProto {
        sf_lua::BcProto {
            source: None,
            source_name: std::rc::Rc::from("test.lua"),
            line_defined: 0,
            num_params,
            is_vararg: false,
            max_stack: 16,
            loc_vars: Vec::new(),
            line_info: Vec::new(),
            kstr: kstr.iter().map(|s| Some(s.as_bytes().to_vec())).collect(),
            knum: Vec::new(),
            kproto,
            // A hand-built proto: the executor makes the constants' values on use (perf-r68).
            kvalues: Vec::new(),
            kglobals: Vec::new(),
            code,
        }
    }

    fn classes(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    /// `function Make() return X:new() end; local c = Make(); c:Foo()`.
    ///
    /// The `Make` prototype is kproto 0. In the root, `CLOSURE 0` binds it to the global `Make`;
    /// the call to `Make` produces a token from its return summary, and that token is then
    /// indexed by `Foo`.
    fn make_and_use(member: &str) -> sf_lua::BcProto {
        let maker = proto(
            vec![
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 1),
                word(sf_lua::bcexec::OP_CALL, 0, 1),
                word(sf_lua::bcexec::OP_RETURN, 0, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["X", "new"],
            0,
            Vec::new(),
        );
        proto(
            vec![
                word(sf_lua::bcexec::OP_CLOSURE, 0, 0),
                word(sf_lua::bcexec::OP_SETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_CALL, 0, 1),
                word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
                word(sf_lua::bcexec::OP_CALL, 1, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["Make", "new", member],
            0,
            vec![maker],
        )
    }

    #[test]
    fn a_returned_constructor_is_followed_at_its_call_site() {
        let scan = derive_from_protos(&classes(&["X"]), vec![make_and_use("Foo")]);
        assert_eq!(
            scan.functions_with_returns, 1,
            "the return summary was not built"
        );
        assert!(
            scan.return_tokens >= 1,
            "no instance token came from the return"
        );
        assert_eq!(
            scan.entries.len(),
            1,
            "the call site's use was not recorded"
        );
        let entry = scan.entries.first().expect("one entry");
        assert_eq!(entry.entry.class, "X");
        assert_eq!(entry.entry.name, "Foo");
        assert_eq!(entry.entry.evidence, "return");
        assert!(entry.via_return >= 1);
        assert_eq!(entry.via_parameter, 0);
        assert_eq!(scan.uses_via_return, 1);
    }

    /// The positive control: the same program with a different member name produces that name,
    /// and only that name.
    #[test]
    fn a_seeded_member_rename_changes_the_derivation() {
        let left = derive_from_protos(&classes(&["X"]), vec![make_and_use("Foo")]);
        let right = derive_from_protos(&classes(&["X"]), vec![make_and_use("Bar")]);
        assert_eq!(
            left.entries.first().map(|e| e.entry.name.as_str()),
            Some("Foo")
        );
        assert_eq!(
            right.entries.first().map(|e| e.entry.name.as_str()),
            Some("Bar")
        );
        assert!(left.entries.iter().all(|e| e.entry.name != "Bar"));
        assert!(right.entries.iter().all(|e| e.entry.name != "Foo"));
    }

    /// `function Use(p) p:Foo() end; Use(X:new())`: the argument is followed into the parameter.
    #[test]
    fn a_parameter_receives_the_class_its_call_site_passes() {
        let user = proto(
            vec![
                word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 0),
                word(sf_lua::bcexec::OP_CALL, 1, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["Foo"],
            1,
            Vec::new(),
        );
        let root = proto(
            vec![
                word(sf_lua::bcexec::OP_CLOSURE, 0, 0),
                word(sf_lua::bcexec::OP_SETGLOBAL, 0, 1),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
                word(sf_lua::bcexec::OP_CALL, 0, 1),
                word(sf_lua::bcexec::OP_SETLOCAL, 0, 2),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 1),
                word(sf_lua::bcexec::OP_GETLOCAL, 0, 2),
                word(sf_lua::bcexec::OP_CALL, 3, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["X", "Use", "new"],
            0,
            vec![user],
        );
        let scan = derive_from_protos(&classes(&["X"]), vec![root]);
        assert_eq!(scan.parameter_slots, 1);
        assert_eq!(scan.parameter_slots_unique, 1);
        assert_eq!(scan.entries.len(), 1, "the parameter use was not recorded");
        let entry = scan.entries.first().expect("one entry");
        assert_eq!(entry.entry.name, "Foo");
        assert_eq!(entry.entry.evidence, "parameter");
        assert_eq!(entry.via_parameter, 1);
        assert_eq!(entry.via_return, 0);
    }

    /// The refusal that makes the placement precise: the same function called with two classes
    /// has an ambiguous parameter, and **no** entry is derived from it.
    #[test]
    fn an_ambiguous_parameter_is_refused_not_attributed() {
        let user = proto(
            vec![
                word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 0),
                word(sf_lua::bcexec::OP_CALL, 1, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["Foo"],
            1,
            Vec::new(),
        );
        // Two calls: Use(X:new()) and Use(Y:new()).
        let root = proto(
            vec![
                word(sf_lua::bcexec::OP_CLOSURE, 0, 0),
                word(sf_lua::bcexec::OP_SETGLOBAL, 0, 1),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
                word(sf_lua::bcexec::OP_CALL, 0, 1),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 1),
                word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
                word(sf_lua::bcexec::OP_CALL, 1, 0),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 3),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
                word(sf_lua::bcexec::OP_CALL, 1, 1),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 1),
                word(sf_lua::bcexec::OP_GETLOCAL, 0, 1),
                word(sf_lua::bcexec::OP_CALL, 2, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["X", "Use", "new", "Y"],
            0,
            vec![user],
        );
        let scan = derive_from_protos(&classes(&["X", "Y"]), vec![root]);
        assert_eq!(scan.parameter_slots, 1);
        assert_eq!(scan.parameter_slots_ambiguous, 1);
        assert_eq!(
            scan.entries.len(),
            0,
            "a member was placed on an ambiguous parameter"
        );
        assert!(scan.ambiguous_indexes >= 1, "the refusal was not counted");
    }

    /// A function defined twice is not resolved: the call is refused and no member is placed.
    #[test]
    fn a_global_with_two_definitions_is_refused() {
        let maker = || {
            proto(
                vec![
                    word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                    word(sf_lua::bcexec::OP_PUSHSELF, 0, 1),
                    word(sf_lua::bcexec::OP_CALL, 0, 1),
                    word(sf_lua::bcexec::OP_RETURN, 0, 0),
                    word(sf_lua::bcexec::OP_END, 0, 0),
                ],
                &["X", "new"],
                0,
                Vec::new(),
            )
        };
        // Chunk A defines `Make`; chunk B redefines it. A third chunk calls it.
        let first = proto(
            vec![
                word(sf_lua::bcexec::OP_CLOSURE, 0, 0),
                word(sf_lua::bcexec::OP_SETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["Make"],
            0,
            vec![maker()],
        );
        let second = proto(
            vec![
                word(sf_lua::bcexec::OP_CLOSURE, 0, 0),
                word(sf_lua::bcexec::OP_SETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["Make"],
            0,
            vec![maker()],
        );
        let caller = proto(
            vec![
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_CALL, 0, 1),
                word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 1),
                word(sf_lua::bcexec::OP_CALL, 1, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["Make", "Foo"],
            0,
            Vec::new(),
        );
        let scan = derive_from_protos(&classes(&["X"]), vec![first, second, caller]);
        assert_eq!(scan.entries.len(), 0, "an ambiguous global was resolved");
        assert_eq!(scan.ambiguous_globals, 1);
        assert!(scan.ambiguous_calls >= 1);
    }

    /// The flow's bound: two mutually recursive functions that hand each other a constructor
    /// result reach a fixed point and stop. The negative control is the assertion that the
    /// round count is within the cap *and* that the result is the constructor's class, so a
    /// bail-out that returned nothing would fail.
    #[test]
    fn recursion_reaches_a_fixed_point_and_never_runs_unbounded() {
        // f: return g(); g: return X:new()  (and f is called by the root; g is recursive in f's
        // direction only through the global table, so the fixed point has to carry it).
        let x_new = || {
            vec![
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 1),
                word(sf_lua::bcexec::OP_CALL, 0, 1),
                word(sf_lua::bcexec::OP_RETURN, 0, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ]
        };
        // g returns X:new()
        let g = proto(x_new(), &["X", "new"], 0, Vec::new());
        // f calls g and returns its result; f is kproto 0 of the root.
        let f = proto(
            vec![
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_CALL, 0, 1),
                word(sf_lua::bcexec::OP_RETURN, 0, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["G"],
            0,
            Vec::new(),
        );
        let root = proto(
            vec![
                word(sf_lua::bcexec::OP_CLOSURE, 0, 0),
                word(sf_lua::bcexec::OP_SETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_CLOSURE, 1, 0),
                word(sf_lua::bcexec::OP_SETGLOBAL, 0, 1),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_CALL, 0, 1),
                word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
                word(sf_lua::bcexec::OP_CALL, 1, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["F", "G", "Foo"],
            0,
            vec![f, g],
        );
        let scan = derive_from_protos(&classes(&["X"]), vec![root]);
        assert!(!scan.refused_round_cap, "the fixed point did not converge");
        assert!(scan.rounds <= MAX_INTERPROC_ROUNDS);
        assert_eq!(scan.functions_with_returns, 2);
        assert_eq!(scan.entries.len(), 1);
        assert_eq!(
            scan.entries.first().map(|e| e.entry.name.as_str()),
            Some("Foo")
        );
    }

    /// A global written and read in one straight run is followed even when another chunk also
    /// writes the name (`pMovie = X:new(); pMovie:Foo()`).
    #[test]
    fn a_global_written_and_read_in_one_run_is_followed() {
        let root = proto(
            vec![
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 1),
                word(sf_lua::bcexec::OP_CALL, 0, 1),
                word(sf_lua::bcexec::OP_SETGLOBAL, 0, 2),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 2),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 3),
                word(sf_lua::bcexec::OP_CALL, 0, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["X", "new", "pMovie", "Foo"],
            0,
            Vec::new(),
        );
        let scan = derive_from_protos(&classes(&["X"]), vec![root]);
        assert_eq!(scan.entries.len(), 1);
        let entry = scan.entries.first().expect("one entry");
        assert_eq!(entry.entry.name, "Foo");
        assert_eq!(entry.entry.evidence, "global");
        assert_eq!(entry.via_global, 1);
    }

    /// The same read in a **different chunk**, with the global written twice, is refused: two
    /// writers mean the value a reader sees is decided at run time, and the flow does not guess.
    #[test]
    fn a_global_with_two_writers_is_not_followed_across_chunks() {
        let writer = || {
            proto(
                vec![
                    word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                    word(sf_lua::bcexec::OP_PUSHSELF, 0, 1),
                    word(sf_lua::bcexec::OP_CALL, 0, 1),
                    word(sf_lua::bcexec::OP_SETGLOBAL, 0, 2),
                    word(sf_lua::bcexec::OP_END, 0, 0),
                ],
                &["X", "new", "p"],
                0,
                Vec::new(),
            )
        };
        // A third chunk reads `p` with no write of its own and calls `Bar` on it.
        let reader = proto(
            vec![
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 1),
                word(sf_lua::bcexec::OP_CALL, 0, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["p", "Bar"],
            0,
            Vec::new(),
        );
        let scan = derive_from_protos(&classes(&["X"]), vec![writer(), writer(), reader]);
        assert!(
            scan.entries.iter().all(|entry| entry.entry.name != "Bar"),
            "a member was placed through a global with two writers"
        );
    }

    /// Two runs over the same program are equal, and so is the report around them.
    #[test]
    fn two_runs_are_equal() {
        let run = || derive_from_protos(&classes(&["X"]), vec![make_and_use("Foo")]);
        let first = run();
        let second = run();
        assert_eq!(first.entries, second.entries);
        assert_eq!(first.return_summaries, second.return_summaries);
        assert_eq!(first.rounds, second.rounds);
        assert_eq!(first.local_overlap, second.local_overlap);
    }

    /// An empty program derives nothing and still reports its bounds.
    #[test]
    fn an_empty_program_derives_nothing() {
        let scan = derive_from_protos(&BTreeSet::new(), Vec::new());
        assert!(scan.entries.is_empty());
        assert!(scan.table_entries.is_empty());
        assert_eq!(scan.classes, 0);
        assert_eq!(scan.chunks, 0);
        assert_eq!(scan.rounds, 0);
    }

    /// `local t = {}; t.obj = X:new(); t.obj:Foo()`: the table is created, written with a
    /// literal key and read back in the same straight run.
    fn run_local_table(member: &str) -> sf_lua::BcProto {
        proto(
            vec![
                word(sf_lua::bcexec::OP_CREATETABLE, 0, 0),
                word(sf_lua::bcexec::OP_SETLOCAL, 0, 0),
                word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSTRING, 0, 0),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 1),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
                word(sf_lua::bcexec::OP_CALL, 3, 1),
                word(sf_lua::bcexec::OP_SETTABLE, 3, 3),
                word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
                word(sf_lua::bcexec::OP_GETDOTTED, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 3),
                word(sf_lua::bcexec::OP_CALL, 1, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["obj", "X", "new", member],
            0,
            Vec::new(),
        )
    }

    #[test]
    fn a_run_local_table_is_followed_to_a_member() {
        let scan = derive_from_protos(&classes(&["X"]), vec![run_local_table("Foo")]);
        assert_eq!(scan.tables_created, 1, "the table was not seen");
        assert_eq!(scan.run_table_stores, 1, "the store was not seen");
        assert_eq!(scan.table_reads_run, 1, "the read was not seen");
        assert_eq!(scan.table_entries.len(), 1, "the member was not placed");
        let entry = scan.table_entries.first().expect("one table entry");
        assert_eq!(entry.entry.class, "X");
        assert_eq!(entry.entry.name, "Foo");
        assert_eq!(entry.entry.evidence, "table");
        assert_eq!(entry.via_run, 1);
        assert_eq!(entry.via_named, 0);
        // The local and interprocedural layers are untouched by this program.
        assert_eq!(scan.entries.len(), 0);
    }

    /// The positive control: renaming the one member changes exactly that name.
    #[test]
    fn a_seeded_table_member_rename_changes_the_derivation() {
        let left = derive_from_protos(&classes(&["X"]), vec![run_local_table("Foo")]);
        let right = derive_from_protos(&classes(&["X"]), vec![run_local_table("Bar")]);
        assert_eq!(
            left.table_entries
                .first()
                .map(|entry| entry.entry.name.as_str()),
            Some("Foo")
        );
        assert_eq!(
            right
                .table_entries
                .first()
                .map(|entry| entry.entry.name.as_str()),
            Some("Bar")
        );
        assert!(left
            .table_entries
            .iter()
            .all(|entry| entry.entry.name != "Bar"));
        assert!(right
            .table_entries
            .iter()
            .all(|entry| entry.entry.name != "Foo"));
    }

    /// A global the corpus creates exactly once from a table constructor is followed across
    /// chunks: chunk A writes the field, chunk B reads it.
    #[test]
    fn a_named_table_is_followed_across_chunks() {
        let writer = proto(
            vec![
                word(sf_lua::bcexec::OP_CREATETABLE, 0, 0),
                word(sf_lua::bcexec::OP_SETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSTRING, 0, 1),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 2),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 3),
                word(sf_lua::bcexec::OP_CALL, 2, 1),
                word(sf_lua::bcexec::OP_SETTABLE, 3, 3),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["T", "obj", "X", "new"],
            0,
            Vec::new(),
        );
        let reader = proto(
            vec![
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_GETDOTTED, 0, 1),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
                word(sf_lua::bcexec::OP_CALL, 0, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["T", "obj", "Foo"],
            0,
            Vec::new(),
        );
        let scan = derive_from_protos(&classes(&["X"]), vec![writer, reader]);
        assert_eq!(scan.named_tables, 1, "the global table was not named");
        assert_eq!(scan.named_table_stores, 1);
        assert_eq!(scan.table_reads_named, 1);
        assert_eq!(scan.table_entries.len(), 1);
        let entry = scan.table_entries.first().expect("one table entry");
        assert_eq!(entry.entry.class, "X");
        assert_eq!(entry.entry.name, "Foo");
        assert_eq!(entry.entry.evidence, "table-global");
        assert_eq!(entry.via_named, 1);
    }

    /// The refusal that keeps the placement precise: two classes at one key are not one class.
    #[test]
    fn two_classes_at_one_table_key_are_refused() {
        let store = |class_index: u32, class_name: &str| {
            proto(
                vec![
                    word(sf_lua::bcexec::OP_CREATETABLE, 0, 0),
                    word(sf_lua::bcexec::OP_SETGLOBAL, 0, 0),
                    word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                    word(sf_lua::bcexec::OP_PUSHSTRING, 0, 1),
                    word(sf_lua::bcexec::OP_GETGLOBAL, 0, class_index),
                    word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
                    word(sf_lua::bcexec::OP_CALL, 2, 1),
                    word(sf_lua::bcexec::OP_SETTABLE, 3, 3),
                    word(sf_lua::bcexec::OP_END, 0, 0),
                ],
                &["T", "obj", "new", class_name],
                0,
                Vec::new(),
            )
        };
        let writer_x = store(3, "X");
        // Only one of the two chunks may create `T`; the second chunk writes the same table.
        let second_writer = proto(
            vec![
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSTRING, 0, 1),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 2),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 3),
                word(sf_lua::bcexec::OP_CALL, 2, 1),
                word(sf_lua::bcexec::OP_SETTABLE, 3, 3),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["T", "obj", "Y", "new"],
            0,
            Vec::new(),
        );
        let reader = proto(
            vec![
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_GETDOTTED, 0, 1),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
                word(sf_lua::bcexec::OP_CALL, 0, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["T", "obj", "Foo"],
            0,
            Vec::new(),
        );
        let scan = derive_from_protos(&classes(&["X", "Y"]), vec![writer_x, second_writer, reader]);
        assert!(
            scan.table_entries.is_empty(),
            "a member was placed on an ambiguous table key"
        );
        assert!(
            scan.table_reads_ambiguous >= 1,
            "the ambiguous read was not counted"
        );
    }

    /// A key that also receives a value the flow cannot prove is an instance is refused: the
    /// read may see that other value.
    #[test]
    fn a_non_instance_store_poisons_the_key() {
        let writer = proto(
            vec![
                word(sf_lua::bcexec::OP_CREATETABLE, 0, 0),
                word(sf_lua::bcexec::OP_SETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSTRING, 0, 1),
                word(sf_lua::bcexec::OP_PUSHINT, 0, ((1 << 25) - 1) + 5),
                word(sf_lua::bcexec::OP_SETTABLE, 3, 3),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["T", "obj"],
            0,
            Vec::new(),
        );
        let reader = proto(
            vec![
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_GETDOTTED, 0, 1),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
                word(sf_lua::bcexec::OP_CALL, 0, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ],
            &["T", "obj", "Foo"],
            0,
            Vec::new(),
        );
        let scan = derive_from_protos(&classes(&["X"]), vec![writer, reader]);
        assert!(scan.table_entries.is_empty());
        assert_eq!(scan.table_reads_unstable, 1);
        assert_eq!(scan.table_non_instance_stores, 1);
    }

    /// A branch between the store and the read drops the table's contents: the flow's bound,
    /// asserted rather than assumed. The control is the same program without the branch.
    #[test]
    fn a_branch_between_the_store_and_the_read_drops_the_table() {
        let code = vec![
            word(sf_lua::bcexec::OP_CREATETABLE, 0, 0),
            word(sf_lua::bcexec::OP_SETLOCAL, 0, 0),
            word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
            word(sf_lua::bcexec::OP_PUSHSTRING, 0, 0),
            word(sf_lua::bcexec::OP_GETGLOBAL, 0, 1),
            word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
            word(sf_lua::bcexec::OP_CALL, 3, 1),
            word(sf_lua::bcexec::OP_SETTABLE, 3, 3),
            // A conditional jump starts a fresh segment.
            word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
            word(sf_lua::bcexec::OP_JMPF, 0, 1),
            word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
            word(sf_lua::bcexec::OP_GETDOTTED, 0, 0),
            word(sf_lua::bcexec::OP_PUSHSELF, 0, 3),
            word(sf_lua::bcexec::OP_CALL, 1, 0),
            word(sf_lua::bcexec::OP_END, 0, 0),
        ];
        let scan = derive_from_protos(
            &classes(&["X"]),
            vec![proto(code, &["obj", "X", "new", "Foo"], 0, Vec::new())],
        );
        assert_eq!(scan.run_table_stores, 1, "the store itself was seen");
        assert!(
            scan.table_entries.is_empty(),
            "a table's contents crossed a branch; the bound is not enforced"
        );
    }

    /// A table written into another table is counted, not followed: one level only.
    #[test]
    fn a_nested_table_is_counted_not_followed() {
        let scan = derive_from_protos(
            &classes(&["X"]),
            vec![proto(
                vec![
                    word(sf_lua::bcexec::OP_CREATETABLE, 0, 0),
                    word(sf_lua::bcexec::OP_SETLOCAL, 0, 0),
                    word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
                    word(sf_lua::bcexec::OP_PUSHSTRING, 0, 0),
                    word(sf_lua::bcexec::OP_CREATETABLE, 0, 0),
                    word(sf_lua::bcexec::OP_SETTABLE, 3, 3),
                    word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
                    word(sf_lua::bcexec::OP_GETDOTTED, 0, 0),
                    word(sf_lua::bcexec::OP_PUSHSELF, 0, 1),
                    word(sf_lua::bcexec::OP_CALL, 1, 0),
                    word(sf_lua::bcexec::OP_END, 0, 0),
                ],
                &["sub", "Foo"],
                0,
                Vec::new(),
            )],
        );
        assert_eq!(scan.nested_table_stores, 1);
        assert!(scan.table_entries.is_empty());
        assert_eq!(scan.table_reads_unstable, 1);
    }

    /// `local t = { X:new() }; t[1]:Foo()`: a list constructor is a table with literal integer
    /// keys, and the same run reads one back.
    #[test]
    fn a_list_constructor_is_followed_through_its_integer_key() {
        let scan = derive_from_protos(
            &classes(&["X"]),
            vec![proto(
                vec![
                    word(sf_lua::bcexec::OP_CREATETABLE, 0, 0),
                    word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                    word(sf_lua::bcexec::OP_PUSHSELF, 0, 1),
                    word(sf_lua::bcexec::OP_CALL, 1, 1),
                    word(sf_lua::bcexec::OP_SETLIST, 0, 1),
                    word(sf_lua::bcexec::OP_SETLOCAL, 0, 0),
                    word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
                    word(sf_lua::bcexec::OP_PUSHINT, 0, ((1 << 25) - 1) + 1),
                    word(sf_lua::bcexec::OP_GETTABLE, 0, 0),
                    word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
                    word(sf_lua::bcexec::OP_CALL, 1, 0),
                    word(sf_lua::bcexec::OP_END, 0, 0),
                ],
                &["X", "new", "Foo"],
                0,
                Vec::new(),
            )],
        );
        assert_eq!(
            scan.table_stores_setlist, 1,
            "the list position was not seen"
        );
        assert_eq!(scan.table_reads_run, 1, "the integer-key read was not seen");
        assert_eq!(scan.table_entries.len(), 1);
        let entry = scan.table_entries.first().expect("one entry");
        assert_eq!(entry.entry.name, "Foo");
        assert_eq!(entry.entry.evidence, "table");
    }

    /// `local t = { obj = X:new() }; t.obj:Foo()`: a named-field constructor position.
    #[test]
    fn a_named_field_constructor_is_followed() {
        let scan = derive_from_protos(
            &classes(&["X"]),
            vec![proto(
                vec![
                    word(sf_lua::bcexec::OP_CREATETABLE, 0, 0),
                    word(sf_lua::bcexec::OP_PUSHSTRING, 0, 0),
                    word(sf_lua::bcexec::OP_GETGLOBAL, 0, 1),
                    word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
                    word(sf_lua::bcexec::OP_CALL, 2, 1),
                    word(sf_lua::bcexec::OP_SETMAP, 0, 1),
                    word(sf_lua::bcexec::OP_SETLOCAL, 0, 0),
                    word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
                    word(sf_lua::bcexec::OP_GETDOTTED, 0, 0),
                    word(sf_lua::bcexec::OP_PUSHSELF, 0, 3),
                    word(sf_lua::bcexec::OP_CALL, 1, 0),
                    word(sf_lua::bcexec::OP_END, 0, 0),
                ],
                &["obj", "X", "new", "Foo"],
                0,
                Vec::new(),
            )],
        );
        assert_eq!(scan.table_stores_setmap, 1, "the map position was not seen");
        assert_eq!(scan.table_entries.len(), 1);
        assert_eq!(
            scan.table_entries
                .first()
                .map(|entry| entry.entry.name.as_str()),
            Some("Foo")
        );
    }

    /// Two derivations of the one program are equal, table layer included.
    #[test]
    fn two_table_runs_are_equal() {
        let run = || derive_from_protos(&classes(&["X"]), vec![run_local_table("Foo")]);
        let first = run();
        let second = run();
        assert_eq!(first.table_entries, second.table_entries);
        assert_eq!(first.table_reads, second.table_reads);
        assert_eq!(first.tables_created, second.tables_created);
        assert_eq!(first.rounds, second.rounds);
    }
}

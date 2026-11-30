// SPDX-License-Identifier: GPL-3.0-or-later
//! Deriving the **instance surface**: the members the corpus reaches on a value `X:new()` returns.
//!
//! The member scan ([`crate::member_scan`]) recovered the class tables' members - `new` above all -
//! and the census then moved its stop one line further: `new` yields nothing, so the value it
//! returned was nil and the next access indexed it (`index a nil` 895 -> 1,054;
//! `evidence/wave-u-07-members.md`). The names of the methods a script calls on that value are
//! **not** in the member table, because they are not reached through a global: the receiver is a
//! local, and the parser resolves locals to stack slots.
//!
//! **The instrument is a bounded value-flow over the compiled chunks.** Slots are explicit there
//! (`OP_GETLOCAL` / `OP_SETLOCAL` take a slot number; parameters occupy the low slots), so a
//! constructor's result can be followed without re-implementing the parser's scope bookkeeping:
//!
//! * a class table is a global with a measured `new` member (the caller passes the set, read from
//!   [`crate::member_surface_table`] - this module never decides who a class is);
//! * `OP_GETGLOBAL X; OP_PUSHSELF new; ...; OP_CALL` produces a token `Instance(X)`;
//! * `OP_SETLOCAL n` binds slot `n` to that token; `OP_GETLOCAL n` reads it back;
//! * an index of an `Instance(X)` token by a constant name (`OP_GETDOTTED` / `OP_PUSHSELF`) is a
//!   member of `X`'s instances, and the **next instruction that consumes the token** decides the
//!   shape: a call makes it a method (through `:`) or a function field (through `.`), another
//!   index makes it a table, and anything else makes it a value.
//!
//! **Why the compiled chunks and not the sources.** The AST keeps a local's slot but not its
//! name (`ast::Stat::Local` carries the names, `ast::VarRef::Local` only the slot), so an AST
//! instrument would have to re-implement the parser's `next_slot`/scope discipline - a second
//! implementation that could silently disagree with the first. The bytecode carries the slot
//! numbers the runtime actually uses, and it is the population the execution census runs. The
//! cost is stated in the result: the sources' looser spelling is not read by this instrument.
//!
//! **What it cannot see, and counts instead of guessing.** An instance that is stored in a global,
//! passed as an argument, returned, or written into a table is *not* followed: those are counted
//! (`escapes_*`) and their later method calls are invisible. So is an index by a key that is not
//! a constant string ([`InstanceScan::dynamic_indexes`]), and a base whose type the flow lost
//! (`undecoded_bases`).
//!
//! **Control flow.** The flow is only propagated along straight-line instruction runs. Every jump
//! instruction and every jump target starts a fresh segment (stack and slots cleared), so a token
//! is never carried across a branch where two paths could disagree. That is deliberately
//! conservative: it can lose a binding, never invent one. The alternative - a merge lattice over
//! basic blocks - would recover a few more bindings and require the whole dataflow to be trusted;
//! the report says which exclusion this is.
//!
//! **A member a source writes on an instance is the script's field, not the engine's.** `c.foo = v`
//! is counted as a write and excluded from the surface, exactly as [`crate::member_scan`] excludes
//! `t.f = v` on a host table and the global scan excludes every global a chunk writes.

use std::collections::{BTreeMap, BTreeSet};

use crate::host::MemberShape;

/// The deepest compiled-function nesting the scan descends (a guard, not a corpus fact).
pub const MAX_PROTO_DEPTH: usize = 128;

/// The members the flow found on one class's instances.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InstanceUses {
    /// Positions where the member is consumed as a call's callee.
    pub calls: u32,
    /// Of `calls`, the positions reached through `:`, where the receiver is implicit.
    pub method_calls: u32,
    /// Positions where the member is the base of another index.
    pub indexes: u32,
    /// Positions where the member is consumed as a value (argument, operand, condition, return).
    pub values: u32,
    /// Positions that **write** the member (`c.foo = ...`): a script's field, not the engine's.
    pub writes: u32,
}

impl InstanceUses {
    /// Whether the flow saw this member read at all.
    pub fn has_use(self) -> bool {
        self.calls > 0 || self.indexes > 0 || self.values > 0
    }
}

/// One derived instance member.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivedInstance {
    /// The class table the instances came from: a host table with a measured `new`.
    pub class: String,
    /// The member's spelling, byte for byte as the chunk's constant table carries it.
    pub name: String,
    /// The shape the flow's use of the member asks for.
    pub shape: MemberShape,
    /// Where the shape came from: `flow` for every entry (no source half is read here).
    pub evidence: &'static str,
    /// Times the token was produced by an index of an instance.
    pub reads: u32,
    /// Call positions.
    pub calls: u32,
    /// `:` call positions.
    pub method_calls: u32,
    /// Index-base positions.
    pub indexes: u32,
    /// Value positions.
    pub values: u32,
    /// The tolua register's class-method address when the register carries this class and member.
    pub register: Option<u32>,
}

/// The whole instance derivation, before it is written down as Rust.
#[derive(Clone, Debug, Default)]
pub struct InstanceScan {
    /// One entry per measured instance member, in (class, name) order.
    pub entries: Vec<DerivedInstance>,
    /// Class tables the scan rooted at.
    pub classes: usize,
    /// Classes that have at least one measured instance member.
    pub classes_with_members: usize,
    /// Distinct member spellings across all classes.
    pub names: usize,
    /// Constructor calls recognised (`X:new` / `X.new` whose result token was produced).
    pub constructors: u32,
    /// Constructor results bound to a local slot (`local c = X:new(...)`).
    pub local_bindings: u32,
    /// Constructor results indexed directly (`X:new():m()`, `X:new().f`).
    pub direct_chains: u32,
    /// Instances stored in a global: not followed.
    pub escapes_global: u32,
    /// Instances passed as a call argument: not followed.
    pub escapes_argument: u32,
    /// Instances returned from a function: not followed.
    pub escapes_return: u32,
    /// Instances written into a table (including a table constructor): not followed.
    pub escapes_table: u32,
    /// Instances consumed by an operation that does not carry them (arithmetic, comparison,
    /// concatenation, `not`, `OP_POP`): not followed.
    pub escapes_dropped: u32,
    /// Index expressions on an instance whose key is not a constant string: no spelling.
    pub dynamic_indexes: u32,
    /// Index bases the flow could not attribute to a class (the token was not an instance).
    pub undecoded_bases: u32,
    /// Members a chunk writes on an instance: a script's field, excluded from the surface.
    pub written: u32,
    /// Of `written`, the ones no chunk also reads.
    pub written_only: u32,
    /// Members used as a callee *and* as an index base: one stub value cannot serve both.
    pub mixed: u32,
    /// Members whose shape is `Method`.
    pub methods: usize,
    /// Members whose shape is `Function`.
    pub functions: usize,
    /// Members whose shape is `Table`.
    pub tables: usize,
    /// Members whose shape is `Scalar`.
    pub scalars: usize,
    /// Members the tolua register also carries as a class method (with a decoded arity).
    pub registered: usize,
    /// Chunks scanned.
    pub chunks: usize,
    /// Chunks that did not undump.
    pub load_failures: usize,
}

/// The shape policy for an instance member, in one place so the table and its test agree.
///
/// The order is the member scan's: a `:` call beats a dotted call, a call beats an index, and an
/// index beats a bare value. It is a **use** fact, not a recovered type.
pub fn shape_for(uses: InstanceUses) -> (MemberShape, &'static str) {
    if uses.method_calls > 0 {
        (MemberShape::Method, "flow")
    } else if uses.calls > 0 {
        (MemberShape::Function, "flow")
    } else if uses.indexes > 0 {
        (MemberShape::Table, "flow")
    } else {
        (MemberShape::Scalar, "flow")
    }
}

/// The class spellings the corpus can construct: a table-shaped host global with a measured
/// `new` member.
///
/// Read from the two committed surfaces rather than written here, so the instance derivation and
/// its test cannot disagree about who a class is.
pub fn measured_classes() -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for entry in crate::host_surface_table::HOST_SURFACE.iter() {
        if entry.shape != crate::host::HostShape::Table {
            continue;
        }
        if crate::member_surface_table::find_member(entry.name, "new").is_some() {
            out.insert(entry.name.to_string());
        }
    }
    out
}

/// Derive the instance surface from the compiled chunks.
///
/// `classes` are the global spellings whose class table has a measured `new` member. `chunks` are
/// `case-folded stored path -> bytes`; the path is used only in an undump error this function does
/// not keep.
pub fn derive(classes: &BTreeSet<String>, chunks: &[(String, Vec<u8>)]) -> InstanceScan {
    let mut flow = Flow {
        classes,
        uses: BTreeMap::new(),
        scan: InstanceScan {
            classes: classes.len(),
            chunks: chunks.len(),
            ..InstanceScan::default()
        },
    };
    for (key, bytes) in chunks {
        match sf_lua::undump(&format!("pak `{key}'"), bytes) {
            Ok(proto) => flow.walk_proto(&proto, 0),
            Err(_) => flow.scan.load_failures = flow.scan.load_failures.saturating_add(1),
        }
    }

    let Flow { uses, mut scan, .. } = flow;
    let mut classes_with_members: BTreeSet<String> = BTreeSet::new();
    for ((class, name), counts) in uses {
        if counts.writes > 0 {
            scan.written = scan.written.saturating_add(1);
            if !counts.has_use() {
                scan.written_only = scan.written_only.saturating_add(1);
            }
            continue;
        }
        if !counts.has_use() {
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
        classes_with_members.insert(class.clone());
        let register = crate::surface::find_method(&class, &name).map(|entry| entry.address);
        if register.is_some() {
            scan.registered = scan.registered.saturating_add(1);
        }
        scan.entries.push(DerivedInstance {
            reads: counts
                .calls
                .saturating_add(counts.indexes)
                .saturating_add(counts.values),
            calls: counts.calls,
            method_calls: counts.method_calls,
            indexes: counts.indexes,
            values: counts.values,
            class,
            name,
            shape,
            evidence,
            register,
        });
    }
    scan.classes_with_members = classes_with_members.len();
    scan.names = scan
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect::<BTreeSet<&str>>()
        .len();
    scan
}

/// Where an instance token is consumed, for the escape counters.
#[derive(Clone, Copy)]
enum Escape {
    Global,
    Return,
    Table,
    Dropped,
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
    /// `class`'s instance, produced by calling `class.new`. `bound` records whether it has been
    /// stored in a local slot (a direct chain is counted apart from a local binding).
    Instance { class: String, bound: bool },
    /// An index of an instance: a member whose shape is decided by how the token is consumed.
    Member {
        class: String,
        name: String,
        method: bool,
    },
}

impl Token {
    fn is_instance(&self) -> bool {
        matches!(self, Token::Instance { .. })
    }
}

struct Flow<'a> {
    classes: &'a BTreeSet<String>,
    uses: BTreeMap<(String, String), InstanceUses>,
    scan: InstanceScan,
}

impl Flow<'_> {
    fn walk_proto(&mut self, proto: &sf_lua::BcProto, depth: usize) {
        if depth > MAX_PROTO_DEPTH {
            return;
        }
        self.run(proto);
        for sub in &proto.kproto {
            self.walk_proto(sub, depth.saturating_add(1));
        }
    }

    fn record(&mut self, class: &str, name: &str, use_kind: UseKind) {
        let slot = self
            .uses
            .entry((class.to_string(), name.to_string()))
            .or_default();
        match use_kind {
            UseKind::Call { method } => {
                slot.calls = slot.calls.saturating_add(1);
                if method {
                    slot.method_calls = slot.method_calls.saturating_add(1);
                }
            }
            UseKind::Index => slot.indexes = slot.indexes.saturating_add(1),
            UseKind::Value => slot.values = slot.values.saturating_add(1),
            UseKind::Write => slot.writes = slot.writes.saturating_add(1),
        }
    }

    /// One straight-line run of a function's code.
    fn run(&mut self, proto: &sf_lua::BcProto) {
        let code = &proto.code;
        if code.is_empty() {
            return;
        }
        let boundaries = segment_boundaries(code);
        // The VM's stack: parameters and the vararg table occupy the low slots, locals are
        // written into their slot with `OP_SETLOCAL`, and expressions push above them. Mirroring
        // it exactly is what makes `OP_CALL`'s absolute `A` operand mean the same thing here.
        let base = (proto.num_params.max(0) as usize)
            .saturating_add(usize::from(proto.is_vararg))
            .min(4096);
        let mut stack: Vec<Token> = vec![Token::Unknown; base];
        for (at, &word) in code.iter().enumerate() {
            if boundaries.contains(&at) {
                // A segment boundary forgets every type but keeps the stack's depth, so slot
                // numbers keep meaning what the compiler meant. No token crosses a branch.
                stack.fill(Token::Unknown);
                while stack.len() < base {
                    stack.push(Token::Unknown);
                }
            }
            match word & 0x3f {
                sf_lua::bcexec::OP_END => {}
                sf_lua::bcexec::OP_RETURN => {
                    let from = ((word >> 6) as usize).min(stack.len());
                    let values = stack.split_off(from);
                    for token in values {
                        self.note_value(token, Escape::Return);
                    }
                    // A `return` in one branch does not end the function's code: the other
                    // branch follows, at a jump target, with a fresh segment.
                    stack.truncate(base);
                }
                sf_lua::bcexec::OP_CALL | sf_lua::bcexec::OP_TAILCALL => {
                    let a = ((word >> 15) as usize).min(stack.len());
                    let b = (word >> 6) & 0x1ff;
                    let func = stack.get(a).cloned().unwrap_or(Token::Unknown);
                    // The arguments are whatever sits above the callee, exactly as the VM sees
                    // them. An instance among them is not followed.
                    for token in stack.iter().skip(a.saturating_add(1)) {
                        if token.is_instance() {
                            self.scan.escapes_argument =
                                self.scan.escapes_argument.saturating_add(1);
                        }
                    }
                    let results = self.results_of(func, b);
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
                        if let Some(token) = stack.pop() {
                            self.note_value(token, Escape::Dropped);
                        }
                    }
                }
                sf_lua::bcexec::OP_PUSHINT
                | sf_lua::bcexec::OP_PUSHNUM
                | sf_lua::bcexec::OP_PUSHNEGNUM
                | sf_lua::bcexec::OP_PUSHUPVALUE
                | sf_lua::bcexec::OP_CREATETABLE => stack.push(Token::Unknown),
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
                    if self.classes.contains(&name) {
                        stack.push(Token::Class(name));
                    } else {
                        stack.push(Token::Unknown);
                    }
                }
                op @ (sf_lua::bcexec::OP_GETDOTTED | sf_lua::bcexec::OP_PUSHSELF) => {
                    let k = (word >> 6) as usize;
                    let name = const_name(proto, k);
                    let base = stack.pop().unwrap_or(Token::Unknown);
                    let value =
                        self.index_token(base.clone(), &name, op == sf_lua::bcexec::OP_PUSHSELF);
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
                        (Token::Instance { class, .. }, Token::Str(name)) => Token::Member {
                            class: class.clone(),
                            name: name.clone(),
                            method: false,
                        },
                        (Token::Instance { .. }, _) => {
                            self.scan.dynamic_indexes = self.scan.dynamic_indexes.saturating_add(1);
                            Token::Unknown
                        }
                        _ => {
                            self.note_index_base(base);
                            Token::Unknown
                        }
                    };
                    if key.is_instance() {
                        self.scan.escapes_table = self.scan.escapes_table.saturating_add(1);
                    }
                    stack.push(value);
                }
                sf_lua::bcexec::OP_GETINDEXED => {
                    let base = stack.pop().unwrap_or(Token::Unknown);
                    if base.is_instance() {
                        self.scan.dynamic_indexes = self.scan.dynamic_indexes.saturating_add(1);
                    } else {
                        self.note_index_base(base);
                    }
                    stack.push(Token::Unknown);
                }
                sf_lua::bcexec::OP_SETLOCAL => {
                    let l = (word >> 6) as usize;
                    let token = stack.pop().unwrap_or(Token::Unknown);
                    let token = match token {
                        Token::Instance { class, .. } => {
                            self.scan.local_bindings = self.scan.local_bindings.saturating_add(1);
                            Token::Instance { class, bound: true }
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
                    self.note_value(token, Escape::Global);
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
                    let value = stack.last().cloned().unwrap_or(Token::Unknown);
                    if let (Token::Instance { class, .. }, Token::Str(name)) = (&table, &key) {
                        self.record(class, name, UseKind::Write);
                        self.note_value(key, Escape::Table);
                        self.note_value(value, Escape::Table);
                    } else {
                        self.note_index_base(table);
                        self.note_value(key, Escape::Table);
                        self.note_value(value, Escape::Table);
                    }
                    let keep = stack.len().saturating_sub(b);
                    stack.truncate(keep);
                }
                sf_lua::bcexec::OP_SETLIST => {
                    let b = ((word >> 6) & 0x1ff) as usize;
                    let table_at = stack.len().saturating_sub(b.saturating_add(1));
                    let values = stack.split_off(table_at.saturating_add(1));
                    for token in values {
                        self.note_value(token, Escape::Table);
                    }
                }
                sf_lua::bcexec::OP_SETMAP => {
                    let n = (word >> 6) as usize;
                    for _ in 0..n.min(4096) {
                        let value = stack.pop().unwrap_or(Token::Unknown);
                        let key = stack.pop().unwrap_or(Token::Unknown);
                        self.note_value(value, Escape::Table);
                        self.note_value(key, Escape::Table);
                    }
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
                    self.note_value(left, Escape::Dropped);
                    self.note_value(right, Escape::Dropped);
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
                    self.note_value(token, Escape::Dropped);
                    stack.push(Token::Unknown);
                }
                sf_lua::bcexec::OP_CONCAT => {
                    let n = (word >> 6) as usize;
                    for _ in 0..n.min(4096) {
                        let token = stack.pop().unwrap_or(Token::Unknown);
                        self.note_value(token, Escape::Dropped);
                    }
                    stack.push(Token::Unknown);
                }
                sf_lua::bcexec::OP_MINUS | sf_lua::bcexec::OP_NOT => {
                    let token = stack.pop().unwrap_or(Token::Unknown);
                    self.note_value(token, Escape::Dropped);
                    stack.push(Token::Unknown);
                }
                sf_lua::bcexec::OP_JMPT | sf_lua::bcexec::OP_JMPF => {
                    let token = stack.pop().unwrap_or(Token::Unknown);
                    self.note_value(token, Escape::Dropped);
                }
                sf_lua::bcexec::OP_CLOSURE => {
                    let b = ((word >> 6) & 0x1ff) as usize;
                    for _ in 0..b.min(4096) {
                        let token = stack.pop().unwrap_or(Token::Unknown);
                        self.note_value(token, Escape::Dropped);
                    }
                    stack.push(Token::Unknown);
                }
                // Jumps are segment boundaries: the next instruction starts with a fresh state.
                sf_lua::bcexec::OP_JMPONT | sf_lua::bcexec::OP_JMPONF => {
                    // On the fallthrough the condition value is consumed; on the jump it is kept
                    // and used by `JMPT`/`JMPF` at the target. This scan follows the fallthrough,
                    // so the depth must drop by one to keep absolute slots aligned.
                    stack.pop();
                }
                sf_lua::bcexec::OP_FORPREP | sf_lua::bcexec::OP_LFORPREP => {
                    // The fallthrough is the loop body: `FORPREP` keeps its control triple, and
                    // `LFORPREP` has just pushed the first key/value pair.
                    if word & 0x3f == sf_lua::bcexec::OP_LFORPREP {
                        stack.push(Token::Unknown);
                        stack.push(Token::Unknown);
                    }
                }
                sf_lua::bcexec::OP_FORLOOP | sf_lua::bcexec::OP_LFORLOOP => {
                    // The fallthrough leaves the loop and drops the control triple.
                    let keep = stack.len().saturating_sub(3);
                    stack.truncate(keep);
                }
                sf_lua::bcexec::OP_JMP | sf_lua::bcexec::OP_PUSHNILJMP => {}
                _ => {}
            }
        }
    }

    /// The value an index of `base` produces; a member token when the base is an instance.
    fn index_token(&mut self, base: Token, name: &str, method: bool) -> Token {
        match base {
            Token::Instance { class, bound } => {
                if !bound {
                    self.scan.direct_chains = self.scan.direct_chains.saturating_add(1);
                }
                Token::Member {
                    class,
                    name: name.to_string(),
                    method,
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
                self.note_index_base(other);
                Token::Unknown
            }
        }
    }

    /// The result tokens of a call: an instance for a constructor, unknown otherwise.
    fn results_of(&mut self, func: Token, b: u32) -> Vec<Token> {
        match func {
            Token::Ctor(class) => {
                self.scan.constructors = self.scan.constructors.saturating_add(1);
                if b == 0 {
                    // The result is discarded; nothing to follow.
                    return Vec::new();
                }
                let n = if b == sf_lua::bcexec::MULT_RET {
                    1
                } else {
                    (b as usize).min(64)
                };
                // A constructor returns one object; extra result slots (an unusual chunk) are
                // not modelled as instances.
                let mut out = Vec::with_capacity(n);
                out.push(Token::Instance {
                    class,
                    bound: false,
                });
                for _ in 1..n {
                    out.push(Token::Unknown);
                }
                out
            }
            Token::Member {
                class,
                name,
                method,
            } => {
                self.record(&class, &name, UseKind::Call { method });
                results(b)
            }
            _ => results(b),
        }
    }

    /// Note a token consumed as a base of an index that is not an instance.
    fn note_index_base(&mut self, token: Token) {
        match token {
            Token::Member { class, name, .. } => self.record(&class, &name, UseKind::Index),
            Token::Unknown => {
                self.scan.undecoded_bases = self.scan.undecoded_bases.saturating_add(1);
            }
            _ => {}
        }
    }

    /// Note a token consumed as a plain value.
    fn note_value(&mut self, token: Token, escape: Escape) {
        match token {
            Token::Member { class, name, .. } => self.record(&class, &name, UseKind::Value),
            Token::Instance { .. } => match escape {
                Escape::Global => {
                    self.scan.escapes_global = self.scan.escapes_global.saturating_add(1)
                }
                Escape::Return => {
                    self.scan.escapes_return = self.scan.escapes_return.saturating_add(1)
                }
                Escape::Table => {
                    self.scan.escapes_table = self.scan.escapes_table.saturating_add(1)
                }
                Escape::Dropped => {
                    self.scan.escapes_dropped = self.scan.escapes_dropped.saturating_add(1)
                }
            },
            _ => {}
        }
    }
}

/// How a member token is consumed.
#[derive(Clone, Copy)]
enum UseKind {
    Call { method: bool },
    Index,
    Value,
    Write,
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

/// `bcexec`'s signed-argument excess (`MAXARG_S`), repeated here because it is private there.
const MAXARG_S: i64 = (1 << 25) - 1;

/// The string constant at `k`, or the empty string when the constant is absent.
fn const_name(proto: &sf_lua::BcProto, k: usize) -> String {
    match proto.kstr.get(k).and_then(|s| s.clone()) {
        Some(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        None => String::new(),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn word(op: u32, a: u32, b: u32) -> u32 {
        (op & 0x3f) | (b << 6) | (a << 15)
    }

    fn proto(code: Vec<u32>, kstr: &[&str], num_params: i32) -> sf_lua::BcProto {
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
            kproto: Vec::new(),
            // A hand-built proto: the executor makes the constants' values on use (perf-r68).
            kvalues: Vec::new(),
            kglobals: Vec::new(),
            code,
        }
    }

    /// `local c = X:new(); c:Foo()` binds the instance to a local and records `X.Foo`.
    #[test]
    fn a_local_binding_is_followed_to_a_method() {
        let code = vec![
            word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
            word(sf_lua::bcexec::OP_PUSHSELF, 0, 1),
            word(sf_lua::bcexec::OP_CALL, 0, 1),
            word(sf_lua::bcexec::OP_SETLOCAL, 0, 0),
            word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
            word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
            word(sf_lua::bcexec::OP_CALL, 1, 0),
            word(sf_lua::bcexec::OP_END, 0, 0),
        ];
        let classes: BTreeSet<String> = ["X".to_string()].into_iter().collect();
        let mut flow = Flow {
            classes: &classes,
            uses: BTreeMap::new(),
            scan: InstanceScan {
                classes: 1,
                chunks: 1,
                ..InstanceScan::default()
            },
        };
        flow.walk_proto(&proto(code, &["X", "new", "Foo"], 0), 0);
        assert_eq!(flow.scan.constructors, 1, "the constructor was not seen");
        assert_eq!(flow.scan.local_bindings, 1, "the local was not bound");
        let uses = flow
            .uses
            .get(&("X".to_string(), "Foo".to_string()))
            .copied()
            .unwrap_or_default();
        assert_eq!(uses.method_calls, 1, "the method call was not recorded");
        assert_eq!(uses.calls, 1);
        assert_eq!(
            flow.uses.len(),
            1,
            "the flow invented a member the chunk never reads"
        );
    }

    /// The positive control for the derivation: rename the one member the chunk calls and the
    /// flow's result changes by exactly that member and nothing else.
    #[test]
    fn a_seeded_difference_changes_exactly_one_member() {
        let tail = |member: u32| {
            vec![
                word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, 1),
                word(sf_lua::bcexec::OP_CALL, 0, 1),
                word(sf_lua::bcexec::OP_SETLOCAL, 0, 0),
                word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
                word(sf_lua::bcexec::OP_PUSHSELF, 0, member),
                word(sf_lua::bcexec::OP_CALL, 1, 0),
                word(sf_lua::bcexec::OP_END, 0, 0),
            ]
        };
        let classes: BTreeSet<String> = ["X".to_string()].into_iter().collect();
        let mut uses: Vec<BTreeSet<String>> = Vec::new();
        for member in [2u32, 3u32] {
            let mut flow = Flow {
                classes: &classes,
                uses: BTreeMap::new(),
                scan: InstanceScan {
                    classes: 1,
                    chunks: 1,
                    ..InstanceScan::default()
                },
            };
            flow.walk_proto(&proto(tail(member), &["X", "new", "Foo", "Bar"], 0), 0);
            uses.push(flow.uses.keys().map(|(_, name)| name.clone()).collect());
        }
        assert_eq!(uses.first().map(|set| set.len()), Some(1));
        let left = uses.first().cloned().unwrap_or_default();
        let right = uses.get(1).cloned().unwrap_or_default();
        assert!(left.contains("Foo") && !left.contains("Bar"));
        assert!(right.contains("Bar") && !right.contains("Foo"));
    }

    /// A branch between the constructor and the use drops the binding: the flow does not carry a
    /// token across a jump. This is the instrument's documented bound, asserted rather than
    /// assumed.
    #[test]
    fn a_branch_between_new_and_use_drops_the_binding() {
        let code = vec![
            word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
            word(sf_lua::bcexec::OP_PUSHSELF, 0, 1),
            word(sf_lua::bcexec::OP_CALL, 0, 1),
            word(sf_lua::bcexec::OP_SETLOCAL, 0, 0),
            // `if cond then end` inside the straight run: a conditional jump.
            word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
            word(sf_lua::bcexec::OP_JMPF, 0, 2),
            word(sf_lua::bcexec::OP_GETLOCAL, 0, 0),
            word(sf_lua::bcexec::OP_PUSHSELF, 0, 2),
            word(sf_lua::bcexec::OP_CALL, 1, 0),
            word(sf_lua::bcexec::OP_END, 0, 0),
        ];
        let classes: BTreeSet<String> = ["X".to_string()].into_iter().collect();
        let mut flow = Flow {
            classes: &classes,
            uses: BTreeMap::new(),
            scan: InstanceScan {
                classes: 1,
                chunks: 1,
                ..InstanceScan::default()
            },
        };
        flow.walk_proto(&proto(code, &["X", "new", "Foo"], 0), 0);
        assert_eq!(
            flow.uses.len(),
            0,
            "a token crossed a branch; the flow's bound is not enforced"
        );
        assert!(flow.scan.local_bindings >= 1, "the binding itself was seen");
    }

    /// An instance stored in a global is counted, not followed: `pMovie = X:new(); pMovie:Foo()`
    /// yields no member entry and one `escapes_global`.
    #[test]
    fn an_instance_stored_in_a_global_is_counted_not_followed() {
        let code = vec![
            word(sf_lua::bcexec::OP_GETGLOBAL, 0, 0),
            word(sf_lua::bcexec::OP_PUSHSELF, 0, 1),
            word(sf_lua::bcexec::OP_CALL, 0, 1),
            word(sf_lua::bcexec::OP_SETGLOBAL, 0, 2),
            word(sf_lua::bcexec::OP_GETGLOBAL, 0, 2),
            word(sf_lua::bcexec::OP_PUSHSELF, 0, 3),
            word(sf_lua::bcexec::OP_CALL, 0, 0),
            word(sf_lua::bcexec::OP_END, 0, 0),
        ];
        let classes: BTreeSet<String> = ["X".to_string()].into_iter().collect();
        let mut flow = Flow {
            classes: &classes,
            uses: BTreeMap::new(),
            scan: InstanceScan {
                classes: 1,
                chunks: 1,
                ..InstanceScan::default()
            },
        };
        flow.walk_proto(&proto(code, &["X", "new", "pMovie", "Foo"], 0), 0);
        assert_eq!(flow.scan.constructors, 1);
        assert_eq!(flow.scan.escapes_global, 1);
        assert_eq!(
            flow.uses.len(),
            0,
            "the flow followed a global it cannot type"
        );
    }

    /// An empty chunk derives nothing through the public entry point.
    #[test]
    fn an_empty_population_derives_nothing() {
        let scan = derive(&BTreeSet::new(), &[]);
        assert!(scan.entries.is_empty());
        assert_eq!(scan.classes, 0);
        assert_eq!(scan.chunks, 0);
    }
}

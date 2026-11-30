// SPDX-License-Identifier: GPL-3.0-or-later
//! Deriving the host surface: the unresolved globals, and how the corpus uses each of them.
//!
//! This is the instrument behind [`crate::host_surface_table`]. It lives in the library rather
//! than in an example for the reason [`crate::observed`] does: the generated table's test must
//! run *the same* derivation the generator ran, or the test would only check a transcription.
//!
//! **The name set.** Every `OP_GETGLOBAL` spelling in the shipped compiled chunks, minus the
//! standard library's globals, minus every name any shipped chunk writes with `OP_SETGLOBAL`.
//! That is the execution census's "unresolved global surface" (`evidence/wave-s-06-lua.md` §1).
//!
//! **The shape.** For each name, the positions the official sources read it in: a call's
//! callee, an index's base (`name.field`, `name:method(...)`), or anywhere else. The parser
//! resolves locals to [`sf_lua::ast::VarRef::Local`], so a counted reference is provably a
//! *global* reference in that file. A name with no source use falls back to the bytecode
//! instruction that immediately follows its load, and says so (`evidence` = `instruction`).
//!
//! The split between this module and the example is deliberate: this module reads bytes it is
//! handed, and `examples/host_surface_scan.rs` is what walks the installation's PAK archives
//! (through the `sf-io` dev-dependency, which the library must not have).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use sf_lua::ast::{Block, Chunk, Expr, Field, FunctionProto, Stat, VarRef};

use crate::host::HostShape;

/// The deepest compiled-chunk or syntax-tree nesting the scanners descend (a guard, not a fact
/// about the corpus).
pub const MAX_DEPTH: usize = 128;

/// How a source reads a global name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Uses {
    /// The callee of `name(...)`.
    pub call: u32,
    /// The base of `name.field` / `name[key]` / `name:method(...)`.
    pub index: u32,
    /// Anywhere else: an argument, an operand, a condition, a returned value.
    pub value: u32,
}

/// What the source walk found.
#[derive(Clone, Debug, Default)]
pub struct SourceScan {
    /// Per-name use counts, for the names the walk was asked about.
    pub uses: BTreeMap<String, Uses>,
    /// Files read.
    pub files: usize,
    /// Files that parsed.
    pub parsed: usize,
    /// Files that could not be read or parsed.
    pub failed: usize,
}

/// What one walk over the official sources read, independent of what it looked for.
///
/// Two instruments walk the same corpus: this module's global-use scan and
/// [`crate::member_scan`]'s member-use scan. They share this walk (one set of bounds, one
/// parse), so a difference between their numbers is a difference in what they count, never a
/// difference in what they were able to read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceWalk {
    /// Files read.
    pub files: usize,
    /// Files that parsed.
    pub parsed: usize,
    /// Files that could not be read or parsed.
    pub failed: usize,
}

/// Parse every official source under `root` and hand each parsed chunk to `visit`.
///
/// The walk is bounded: at most [`MAX_SOURCE_FILES`] files, [`MAX_SOURCE_BYTES`] per file, and
/// [`MAX_DIR_DEPTH`] directory levels, in sorted path order. A file that cannot be read, is too
/// large, or does not parse is counted in [`SourceWalk::failed`] and skipped - it never
/// aborts the walk.
pub fn visit_sources(root: &Path, visit: &mut dyn FnMut(&Chunk)) -> SourceWalk {
    let mut walk = SourceWalk::default();
    walk_dir(root, &mut walk, visit, 0);
    walk
}

/// One derived surface entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Derived {
    pub name: String,
    pub shape: HostShape,
    pub evidence: &'static str,
    pub reads: u32,
    pub calls: u32,
    pub indexes: u32,
    pub values: u32,
    pub register: Option<u32>,
    pub register_class: Option<&'static str>,
}

/// The whole derivation, before it is written down as Rust.
#[derive(Clone, Debug, Default)]
pub struct SurfaceScan {
    /// One entry per unresolved global, in name order.
    pub entries: Vec<Derived>,
    /// Distinct global names the chunks read.
    pub reads: usize,
    /// Distinct global names the chunks write.
    pub writes: usize,
    /// Instruction words in the corpus.
    pub words: u64,
    /// Chunks that did not undump (their names are therefore not in the scan).
    pub load_failures: usize,
    /// The source walk's own numbers.
    pub sources: SourceScan,
    /// Entries used as a callee *and* an index base.
    pub mixed: usize,
    /// Entries whose shape has no source use behind it.
    pub without_source_evidence: usize,
    /// Entries the tolua register also carries as a free function.
    pub register_names: usize,
    /// Entries the tolua register also carries as a **class** (its table is installed as a
    /// global). A class has no decoded call arity, so it is counted apart from the free names.
    pub register_classes: usize,
    /// Standard-library globals (the subtraction's first term).
    pub stdlib: usize,
}

/// Derive the surface from the compiled chunks.
///
/// `chunks` are `case-folded stored path -> bytes`; the names of chunks are used only in undump
/// error messages (which this function does not keep: it counts failures).
pub fn derive(chunks: &[(String, Vec<u8>)], source_root: &Path) -> SurfaceScan {
    let stdlib = stdlib_names();
    let mut reads: BTreeMap<String, u32> = BTreeMap::new();
    let mut writes: BTreeSet<String> = BTreeSet::new();
    let mut words: u64 = 0;
    let mut load_failures = 0usize;
    let mut immediate: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    for (key, bytes) in chunks {
        let Ok(proto) = sf_lua::undump(&format!("pak `{key}'"), bytes) else {
            load_failures = load_failures.saturating_add(1);
            continue;
        };
        words = words.saturating_add(count_words(&proto));
        scan_globals(&proto, &mut reads, &mut writes);
        scan_immediate(&proto, &mut immediate);
    }

    let names: Vec<String> = reads
        .keys()
        .filter(|name| !stdlib.contains(*name) && !writes.contains(*name))
        .cloned()
        .collect();
    let wanted: BTreeSet<String> = names.iter().cloned().collect();
    let sources = scan_sources(source_root, &wanted);

    let mut scan = SurfaceScan {
        reads: reads.len(),
        writes: writes.len(),
        words,
        load_failures,
        mixed: 0,
        without_source_evidence: 0,
        register_names: 0,
        register_classes: 0,
        stdlib: stdlib.len(),
        sources,
        entries: Vec::with_capacity(names.len()),
    };
    for name in names {
        let uses = scan.sources.uses.get(&name).copied().unwrap_or_default();
        let (after_calls, after_indexes) = immediate.get(&name).copied().unwrap_or((0, 0));
        let (shape, evidence) = shape_for(uses, after_calls, after_indexes);
        if evidence == "source" && uses.call > 0 && uses.index > 0 {
            scan.mixed = scan.mixed.saturating_add(1);
        }
        if evidence != "source" {
            scan.without_source_evidence = scan.without_source_evidence.saturating_add(1);
        }
        let register = crate::surface::find_free(&name).map(|entry| entry.address);
        if register.is_some() {
            scan.register_names = scan.register_names.saturating_add(1);
        }
        let register_class = crate::surface::CLASS_NAMES
            .iter()
            .copied()
            .find(|class| *class == name);
        if register_class.is_some() {
            scan.register_classes = scan.register_classes.saturating_add(1);
        }
        scan.entries.push(Derived {
            name: name.clone(),
            shape,
            evidence,
            reads: reads.get(&name).copied().unwrap_or(0),
            calls: uses.call,
            indexes: uses.index,
            values: uses.value,
            register,
            register_class,
        });
    }
    scan
}

/// The shape policy, in one place, so the generated table and its test cannot disagree.
///
/// * called and never indexed -> a function;
/// * indexed and never called -> a table;
/// * neither -> a scalar;
/// * both -> a function, counted as mixed (Lua 4.0 has no `call` event and a table's tag 0
///   `gettable` is shared with every other table, so no one stub value can be both).
///
/// A name with no source use takes its shape from the instruction after its load, and is
/// tagged `instruction`; a name with no evidence at all is a scalar tagged `none`. The tags let
/// the evidence file and the tests say how strong each shape claim is.
pub fn shape_for(
    uses: Uses,
    after_load_calls: u32,
    after_load_indexes: u32,
) -> (HostShape, &'static str) {
    if uses == Uses::default() {
        if after_load_calls > 0 {
            (HostShape::Function, "instruction")
        } else if after_load_indexes > 0 {
            (HostShape::Table, "instruction")
        } else {
            (HostShape::Scalar, "none")
        }
    } else if uses.call > 0 {
        (HostShape::Function, "source")
    } else if uses.index > 0 {
        (HostShape::Table, "source")
    } else {
        (HostShape::Scalar, "source")
    }
}

/// The names a freshly installed standard library defines.
///
/// Read from a real state rather than from a list, so the subtraction can never drift from
/// `sf_lua::stdlib::install`.
pub fn stdlib_names() -> BTreeSet<String> {
    let mut st = sf_lua::State::new();
    sf_lua::install(&mut st);
    let mut out = BTreeSet::new();
    for (key, _) in st.globals().borrow().pairs() {
        if let sf_lua::Value::Str(bytes) = key {
            out.insert(String::from_utf8_lossy(&bytes).into_owned());
        }
    }
    out
}

/// Every instruction word in a proto tree, with the nesting bound.
pub fn count_words(proto: &sf_lua::BcProto) -> u64 {
    fn walk(proto: &sf_lua::BcProto, depth: usize) -> u64 {
        if depth > MAX_DEPTH {
            return 0;
        }
        let mut n = u64::try_from(proto.code.len()).unwrap_or(u64::MAX);
        for sub in &proto.kproto {
            n = n.saturating_add(walk(sub, depth.saturating_add(1)));
        }
        n
    }
    walk(proto, 0)
}

/// The globals a proto tree reads and writes, with the occurrence count per read name.
pub fn scan_globals(
    proto: &sf_lua::BcProto,
    reads: &mut BTreeMap<String, u32>,
    writes: &mut BTreeSet<String>,
) {
    fn walk(
        proto: &sf_lua::BcProto,
        depth: usize,
        reads: &mut BTreeMap<String, u32>,
        writes: &mut BTreeSet<String>,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        for &word in &proto.code {
            let op = word & 0x3f;
            // OP_GETGLOBAL = 12, OP_SETGLOBAL = 19 (`sf_lua::bcexec`'s constants).
            if op != sf_lua::bcexec::OP_GETGLOBAL && op != sf_lua::bcexec::OP_SETGLOBAL {
                continue;
            }
            let k = (word >> 6) as usize;
            let Some(Some(bytes)) = proto.kstr.get(k) else {
                continue;
            };
            let name = String::from_utf8_lossy(bytes).into_owned();
            if op == sf_lua::bcexec::OP_GETGLOBAL {
                let slot = reads.entry(name).or_insert(0);
                *slot = slot.saturating_add(1);
            } else {
                writes.insert(name);
            }
        }
        for sub in &proto.kproto {
            walk(sub, depth.saturating_add(1), reads, writes);
        }
    }
    walk(proto, 0, reads, writes);
}

/// Count the instruction immediately after every global load: a call, an index, or neither.
///
/// This is a deliberately shallow signal - it cannot see the arguments between a callee and its
/// `OP_CALL` - and it is used only for names the source walk never saw, tagged `instruction` in
/// the table. It is not the primary shape evidence and is not presented as one.
pub fn scan_immediate(proto: &sf_lua::BcProto, out: &mut BTreeMap<String, (u32, u32)>) {
    fn walk(proto: &sf_lua::BcProto, depth: usize, out: &mut BTreeMap<String, (u32, u32)>) {
        if depth > MAX_DEPTH {
            return;
        }
        let call = sf_lua::bcexec::OP_CALL;
        let tailcall = sf_lua::bcexec::OP_TAILCALL;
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
            let name = String::from_utf8_lossy(bytes).into_owned();
            let next = proto.code.get(position.saturating_add(1)).map(|w| w & 0x3f);
            let slot = out.entry(name).or_insert((0, 0));
            if next == Some(call) || next == Some(tailcall) {
                slot.0 = slot.0.saturating_add(1);
            } else if next.map(|op| index_ops.contains(&op)).unwrap_or(false) {
                slot.1 = slot.1.saturating_add(1);
            }
        }
        for sub in &proto.kproto {
            walk(sub, depth.saturating_add(1), out);
        }
    }
    walk(proto, 0, out);
}

/// Classify every reference to a wanted name in the official sources under `root`.
pub fn scan_sources(root: &Path, wanted: &BTreeSet<String>) -> SourceScan {
    let mut scan = SourceScan::default();
    {
        let mut walker = Walker {
            wanted,
            uses: &mut scan.uses,
        };
        let walk = visit_sources(root, &mut |chunk| walker.walk_chunk(chunk));
        scan.files = walk.files;
        scan.parsed = walk.parsed;
        scan.failed = walk.failed;
    }
    scan
}

/// Source files the walk reads at most.
const MAX_SOURCE_FILES: usize = 200_000;
/// Bytes one source file may have before it is skipped.
const MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
/// Directory levels the walk descends.
const MAX_DIR_DEPTH: usize = 16;

fn walk_dir(dir: &Path, walk: &mut SourceWalk, visit: &mut dyn FnMut(&Chunk), depth: usize) {
    if depth > MAX_DIR_DEPTH || walk.files >= MAX_SOURCE_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<std::path::PathBuf> = entries.flatten().map(|e| e.path()).collect();
    children.sort();
    for path in children {
        if walk.files >= MAX_SOURCE_FILES {
            return;
        }
        if path.is_dir() {
            walk_dir(&path, walk, visit, depth.saturating_add(1));
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("lua"))
            .unwrap_or(false)
        {
            let Ok(meta) = std::fs::metadata(&path) else {
                walk.failed = walk.failed.saturating_add(1);
                continue;
            };
            if meta.len() > MAX_SOURCE_BYTES {
                walk.failed = walk.failed.saturating_add(1);
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                walk.failed = walk.failed.saturating_add(1);
                continue;
            };
            walk.files = walk.files.saturating_add(1);
            let chunk_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("source")
                .to_string();
            match sf_lua::parse(&format!("file `{chunk_name}'"), &bytes) {
                Ok(chunk) => {
                    walk.parsed = walk.parsed.saturating_add(1);
                    visit(&chunk);
                }
                Err(_) => walk.failed = walk.failed.saturating_add(1),
            }
        }
    }
}

/// Where a name appears, syntactically.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Callee,
    Base,
    Value,
}

struct Walker<'a> {
    wanted: &'a BTreeSet<String>,
    uses: &'a mut BTreeMap<String, Uses>,
}

impl Walker<'_> {
    fn walk_chunk(&mut self, chunk: &Chunk) {
        self.walk_proto(&chunk.proto, 0);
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
                for expr in lhs.iter().chain(rhs.iter()) {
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
                self.walk_expr(target, Position::Value, depth);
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
            Expr::Var(VarRef::Global(name)) => {
                let Ok(text) = std::str::from_utf8(name) else {
                    return;
                };
                if !self.wanted.contains(text) {
                    return;
                }
                let slot = self.uses.entry(text.to_string()).or_default();
                match position {
                    Position::Callee => slot.call = slot.call.saturating_add(1),
                    Position::Base => slot.index = slot.index.saturating_add(1),
                    Position::Value => slot.value = slot.value.saturating_add(1),
                }
            }
            Expr::Index(base, key) => {
                self.walk_expr(base, Position::Base, depth.saturating_add(1));
                self.walk_expr(key, Position::Value, depth.saturating_add(1));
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
            Expr::Method(receiver, _, args) => {
                // `name:method(...)` indexes the receiver by the method name, exactly as
                // `name.method` does, so the receiver is an index base.
                self.walk_expr(receiver, Position::Base, depth.saturating_add(1));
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

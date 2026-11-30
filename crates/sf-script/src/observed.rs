// SPDX-License-Identifier: GPL-3.0-or-later
//! Observing how the official scripts call the register: a **lower bound** on declared arity.
//!
//! This module answers one question honestly: *how many arguments does anything actually pass
//! to a declared script-API name?* It reads the parsed syntax tree of the official scripts
//! (`sf_lua::parse` -> [`sf_lua::ast`]) and counts the arguments at every call site of a name
//! in [`crate::surface`].
//!
//! **A call site is a lower bound on the declared arity, never the declared arity.** Lua lets
//! a caller pass fewer arguments than the function declares - the missing parameters arrive as
//! `nil` - so a site that writes two arguments proves the wrapper declares at least two
//! parameters, and proves nothing about three. That asymmetry is why these counts are
//! [`crate::arity::Arity::Observed`] and are never folded into [`crate::arity::Arity::Known`];
//! the declared count is a wrapper-decoding question and stays open.
//!
//! Three call forms reach a name, and the declaration's kind decides which of them is a call
//! site of it (a free name is reached by a free call, a class method by `:` or a dotted call):
//!
//! * `receiver:Name(args)` - a method call; the receiver is implicit and not counted;
//! * `Name(args)` - a free function called by its global name;
//! * `base.Name(args)` - a dotted call of a class method. Every tolua method takes its receiver
//!   as parameter zero, so the first written argument is that receiver and the count has one
//!   subtracted. `CUtlConfigFile.GetString(cfg, 'k')` therefore observes one argument, the
//!   same as `cfg:GetString('k')`.
//!
//! A site is recorded with `exact == false` when its **last** argument is a function call
//! (which may expand to several values) or is derived from the `arg` table of a vararg
//! function. Such a site still gives a lower bound, but it is kept out of the exact histogram
//! so no count is overstated.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_lua::ast::{Block, Chunk, Expr, Field, FunctionProto, Stat, Upvalue, VarRef};

use crate::arity::Arity;
use crate::surface::{SurfaceEntry, SURFACE};

/// How far the corpus walk descends; a guard against a symlink loop, not a corpus fact.
const MAX_CORPUS_DEPTH: usize = 16;

/// How a register name was reached at a call site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallForm {
    /// `receiver:Name(args)` - the receiver is implicit.
    Method,
    /// `Name(args)` - a free function called by its global name.
    Free,
    /// `base.Name(args)` - a class method called with an explicit receiver.
    Dotted,
}

/// One call site of a register declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallSite {
    /// The declaration's name, borrowed from [`crate::surface`].
    pub name: &'static str,
    /// The declaration's class (`None` for a free function).
    pub class: Option<&'static str>,
    /// Which of the three call forms reached it.
    pub form: CallForm,
    /// The argument count the site writes, with a method's or a dotted call's receiver
    /// excluded. When `exact` is false this is a lower bound.
    pub args: usize,
    /// Whether `args` is the exact number of values the call hands over.
    pub exact: bool,
}

/// The register, indexed by name for a call-site lookup.
///
/// The register holds 757 declarations with 757 distinct names (Lua identifies case
/// sensitively), so a name resolves to exactly one declaration and the receiver's class never
/// has to disambiguate *which* entry a site meant - only whether the site's form matches the
/// entry's kind.
pub struct NameIndex {
    by_name: BTreeMap<&'static str, &'static SurfaceEntry>,
}

impl NameIndex {
    /// Build the index over the whole register.
    pub fn register() -> NameIndex {
        let mut by_name = BTreeMap::new();
        for entry in SURFACE.iter() {
            by_name.insert(entry.name, entry);
        }
        NameIndex { by_name }
    }

    /// The declaration a script name denotes, if the register lists it.
    pub fn get(&self, name: &[u8]) -> Option<&'static SurfaceEntry> {
        let text = std::str::from_utf8(name).ok()?;
        self.by_name.get(text).copied()
    }

    /// How many names the index holds.
    pub fn len(&self) -> usize {
        self.by_name.len()
    }

    /// Whether the index is empty (a seeded index in a test can be).
    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }
}

/// The observation accumulated for one declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Call sites of this name, exact and inexact together.
    pub sites: u32,
    /// Call sites whose argument count is exact.
    pub exact: u32,
    /// The smallest argument count any site passed (a lower bound on the declared arity).
    pub min: u32,
    /// The largest argument count any site passed (also a lower bound).
    pub max: u32,
    /// Sites reached through `receiver:Name(...)`.
    pub method_sites: u32,
    /// Sites reached through `Name(...)`.
    pub free_sites: u32,
    /// Sites reached through `base.Name(...)`.
    pub dotted_sites: u32,
    /// The exact histogram for this name: argument count -> number of sites.
    pub counts: BTreeMap<u32, u32>,
}

impl Row {
    fn empty() -> Row {
        Row {
            sites: 0,
            exact: 0,
            min: u32::MAX,
            max: 0,
            method_sites: 0,
            free_sites: 0,
            dotted_sites: 0,
            counts: BTreeMap::new(),
        }
    }

    /// The exact counts as the CSV spells them: `1:5;2:30`, empty when there are none.
    pub fn counts_text(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        for (count, sites) in self.counts.iter() {
            parts.push(format!("{count}:{sites}"));
        }
        parts.join(";")
    }
}

/// All observations, one row per declaration that was called anywhere.
#[derive(Clone, Debug, Default)]
pub struct ObservationSet {
    rows: BTreeMap<&'static str, Row>,
    /// Corpus-wide exact histogram: argument count -> sites.
    histogram: BTreeMap<u32, u64>,
    /// Every call site seen, exact and inexact.
    pub sites: u64,
    /// Sites whose count is exact.
    pub exact_sites: u64,
    /// Sites whose count is only a lower bound.
    pub inexact_sites: u64,
}

impl ObservationSet {
    /// An empty set.
    pub fn new() -> ObservationSet {
        ObservationSet::default()
    }

    /// The row for a name, if it was called at all.
    pub fn row(&self, name: &str) -> Option<&Row> {
        self.rows.get(name)
    }

    /// How many names were called at least once.
    pub fn names_with_sites(&self) -> usize {
        self.rows.len()
    }

    /// How many names were called at least once with an exact count.
    pub fn names_with_exact_sites(&self) -> usize {
        self.rows.values().filter(|row| row.exact > 0).count()
    }

    /// The corpus-wide exact histogram.
    pub fn histogram(&self) -> &BTreeMap<u32, u64> {
        &self.histogram
    }

    /// The named rows, in name order.
    pub fn rows(&self) -> impl Iterator<Item = (&&'static str, &Row)> {
        self.rows.iter()
    }

    fn note(&mut self, site: &CallSite) {
        let row = self.rows.entry(site.name).or_insert_with(Row::empty);
        // The argument count comes from a parsed source file and cannot exceed `usize`; clamp
        // it to `u32` before narrowing so no cast can wrap on a pathological input.
        let args = u32::try_from(site.args).unwrap_or(u32::MAX);
        row.sites = row.sites.saturating_add(1);
        row.min = row.min.min(args);
        row.max = row.max.max(args);
        match site.form {
            CallForm::Method => row.method_sites = row.method_sites.saturating_add(1),
            CallForm::Free => row.free_sites = row.free_sites.saturating_add(1),
            CallForm::Dotted => row.dotted_sites = row.dotted_sites.saturating_add(1),
        }
        if site.exact {
            row.exact = row.exact.saturating_add(1);
            let seen = row.counts.entry(args).or_insert(0);
            *seen = seen.saturating_add(1);
            let total = self.histogram.entry(args).or_insert(0);
            *total = total.saturating_add(1);
            self.exact_sites = self.exact_sites.saturating_add(1);
        } else {
            self.inexact_sites = self.inexact_sites.saturating_add(1);
        }
        self.sites = self.sites.saturating_add(1);
    }

    /// Observe one parsed chunk.
    pub fn observe_chunk(&mut self, chunk: &Chunk, index: &NameIndex) {
        self.walk_proto(&chunk.proto, index);
    }

    /// Observe a call site directly (the form the unit tests and the corpus walker use).
    pub fn observe_site(&mut self, site: &CallSite) {
        self.note(site);
    }

    fn walk_proto(&mut self, proto: &FunctionProto, index: &NameIndex) {
        let scope = Scope {
            vararg_slot: if proto.is_vararg {
                Some(proto.params.len())
            } else {
                None
            },
            upvals: proto.upvalues.as_slice(),
        };
        self.walk_block(&proto.body, index, &scope);
    }

    fn walk_block(&mut self, block: &Block, index: &NameIndex, scope: &Scope) {
        for stat in block.stats.iter() {
            self.walk_stat(stat, index, scope);
        }
    }

    fn walk_stat(&mut self, stat: &Stat, index: &NameIndex, scope: &Scope) {
        match stat {
            Stat::Call(expr) => self.walk_expr(expr, index, scope),
            Stat::Assign(lhs, rhs) => {
                for e in lhs.iter() {
                    self.walk_expr(e, index, scope);
                }
                for e in rhs.iter() {
                    self.walk_expr(e, index, scope);
                }
            }
            Stat::Do(block) => self.walk_block(block, index, scope),
            Stat::While(cond, block) => {
                self.walk_expr(cond, index, scope);
                self.walk_block(block, index, scope);
            }
            Stat::Repeat(block, cond) => {
                self.walk_block(block, index, scope);
                self.walk_expr(cond, index, scope);
            }
            Stat::If(clauses, otherwise) => {
                for (cond, block) in clauses.iter() {
                    self.walk_expr(cond, index, scope);
                    self.walk_block(block, index, scope);
                }
                if let Some(block) = otherwise.as_deref() {
                    self.walk_block(block, index, scope);
                }
            }
            Stat::NumFor(_, first, last, step, block) => {
                self.walk_expr(first, index, scope);
                self.walk_expr(last, index, scope);
                if let Some(step) = step {
                    self.walk_expr(step, index, scope);
                }
                self.walk_block(block, index, scope);
            }
            Stat::GenFor(_, exprs, block) => {
                for e in exprs.iter() {
                    self.walk_expr(e, index, scope);
                }
                self.walk_block(block, index, scope);
            }
            Stat::Function(target, proto) => {
                // `function a.b.c(...)` - the target is an index expression, never a call.
                self.walk_expr(target, index, scope);
                self.walk_proto(proto, index);
            }
            Stat::Local(_, exprs) => {
                for e in exprs.iter() {
                    self.walk_expr(e, index, scope);
                }
            }
            Stat::Return(exprs) => {
                for e in exprs.iter() {
                    self.walk_expr(e, index, scope);
                }
            }
            Stat::Break => {}
        }
    }

    fn walk_expr(&mut self, expr: &Expr, index: &NameIndex, scope: &Scope) {
        match expr {
            Expr::Nil
            | Expr::Num(_)
            | Expr::Str(_)
            | Expr::Varargs
            | Expr::Var(_)
            | Expr::Upval(_) => {}
            Expr::Index(base, key) => {
                self.walk_expr(base, index, scope);
                self.walk_expr(key, index, scope);
            }
            Expr::Function(proto) => self.walk_proto(proto, index),
            Expr::Table(fields) => {
                for field in fields.iter() {
                    match field {
                        Field::List(value) => self.walk_expr(value, index, scope),
                        Field::Named(_, value) => self.walk_expr(value, index, scope),
                        Field::Keyed(key, value) => {
                            self.walk_expr(key, index, scope);
                            self.walk_expr(value, index, scope);
                        }
                    }
                }
            }
            Expr::Call(callee, args) => {
                self.note_call(callee, args, index, scope);
                self.walk_expr(callee, index, scope);
                for value in args.iter() {
                    self.walk_expr(value, index, scope);
                }
            }
            Expr::Method(receiver, name, args) => {
                self.note_method(name, args, index, scope);
                self.walk_expr(receiver, index, scope);
                for value in args.iter() {
                    self.walk_expr(value, index, scope);
                }
            }
            Expr::And(left, right) | Expr::Or(left, right) | Expr::Bin(_, left, right) => {
                self.walk_expr(left, index, scope);
                self.walk_expr(right, index, scope);
            }
            Expr::Un(_, inner) => self.walk_expr(inner, index, scope),
        }
    }

    /// A call `callee(args)`: a free call when the callee is a global free name, a dotted call
    /// when it is a named field whose name the register lists as a class method.
    fn note_call(&mut self, callee: &Expr, args: &[Expr], index: &NameIndex, scope: &Scope) {
        let (entry, form) = match callee {
            Expr::Var(VarRef::Global(name)) => match index.get(name) {
                Some(entry) if entry.class.is_none() => (entry, CallForm::Free),
                // A method's name written as a global is not the engine's function; a name the
                // register does not list is not ours at all. Neither is a call site of the API.
                _ => return,
            },
            Expr::Index(_, key) => {
                let Expr::Str(name) = key.as_ref() else {
                    return;
                };
                match index.get(name) {
                    Some(entry) if entry.class.is_some() => (entry, CallForm::Dotted),
                    _ => return,
                }
            }
            _ => return,
        };
        // A dotted call of a tolua method passes the receiver as parameter zero explicitly, so
        // the first written argument is the receiver and does not count.
        let count = match form {
            CallForm::Dotted => args.len().saturating_sub(1),
            CallForm::Method | CallForm::Free => args.len(),
        };
        let exact = !last_is_multi(args, scope);
        self.note(&CallSite {
            name: entry.name,
            class: entry.class,
            form,
            args: count,
            exact,
        });
    }

    /// A method call `receiver:Name(args)`: counted when the name is a class method.
    fn note_method(&mut self, name: &[u8], args: &[Expr], index: &NameIndex, scope: &Scope) {
        let Some(entry) = index.get(name) else {
            return;
        };
        if entry.class.is_none() {
            // `x:Log(...)` of a free name is not the engine's free function.
            return;
        }
        let exact = !last_is_multi(args, scope);
        self.note(&CallSite {
            name: entry.name,
            class: entry.class,
            form: CallForm::Method,
            args: args.len(),
            exact,
        });
    }
}

/// The function scope a call site sits in: what the `arg` table is and which names are upvalues.
struct Scope<'a> {
    /// The local slot the vararg `arg` table occupies, when the function is a vararg one.
    vararg_slot: Option<usize>,
    /// The enclosing proto's upvalues, so `%arg` can be recognised.
    upvals: &'a [Upvalue],
}

/// Whether the last argument makes a call's count inexact.
fn last_is_multi(args: &[Expr], scope: &Scope) -> bool {
    match args.last() {
        Some(expr) => is_multi(expr, scope),
        None => false,
    }
}

/// Whether an expression can hand over more than one value: a call always can, and anything
/// derived from the vararg `arg` table may (the check is deliberately conservative).
fn is_multi(expr: &Expr, scope: &Scope) -> bool {
    match expr {
        Expr::Call(_, _) | Expr::Method(_, _, _) | Expr::Varargs => true,
        Expr::Var(VarRef::Global(name)) => name.as_slice() == b"arg",
        Expr::Var(VarRef::Local(slot)) => scope.vararg_slot == Some(*slot),
        // A plain `Var` never carries an upvalue reference (that is `Expr::Upval`), but the
        // type permits it; it is not the vararg table either way.
        Expr::Var(VarRef::Upvalue(_)) => false,
        Expr::Upval(VarRef::Upvalue(slot)) => upvalue_is_arg(scope, *slot),
        Expr::Upval(VarRef::Global(name)) => name.as_slice() == b"arg",
        Expr::Upval(VarRef::Local(slot)) => scope.vararg_slot == Some(*slot),
        Expr::Index(base, key) => is_multi(base, scope) || is_multi(key, scope),
        Expr::And(left, right) | Expr::Or(left, right) | Expr::Bin(_, left, right) => {
            is_multi(left, scope) || is_multi(right, scope)
        }
        Expr::Un(_, inner) => is_multi(inner, scope),
        Expr::Table(fields) => fields.iter().any(|field| match field {
            Field::List(value) => is_multi(value, scope),
            Field::Named(_, value) => is_multi(value, scope),
            Field::Keyed(key, value) => is_multi(key, scope) || is_multi(value, scope),
        }),
        // A nested function's `arg` is a different `arg`; its own scope is not this one.
        Expr::Function(_) => false,
        Expr::Nil | Expr::Num(_) | Expr::Str(_) => false,
    }
}

fn upvalue_is_arg(scope: &Scope, slot: usize) -> bool {
    match scope.upvals.get(slot) {
        Some(upvalue) => upvalue.name.as_slice() == b"arg",
        None => false,
    }
}

/// What a corpus walk saw, alongside the observations.
#[derive(Clone, Debug, Default)]
pub struct CorpusObservation {
    /// The observations gathered.
    pub set: ObservationSet,
    /// `.lua` files found under the root.
    pub files: usize,
    /// Files that parsed and were observed.
    pub parsed: usize,
    /// Files whose read failed, labelled.
    pub read_failures: Vec<String>,
    /// Files that failed to parse, labelled with the parser's message.
    pub parse_failures: Vec<String>,
}

impl CorpusObservation {
    /// Whether every file read and parsed.
    pub fn clean(&self) -> bool {
        self.read_failures.is_empty() && self.parse_failures.is_empty()
    }
}

/// Walk every `.lua` file under `root`, parse it, and observe its call sites.
///
/// A file that will not read or parse is recorded and skipped, never fatal: the census is a
/// measurement over what exists, and `parsed / files` states how much of it was seen.
pub fn observe_directory(root: &Path, index: &NameIndex) -> CorpusObservation {
    let mut out = CorpusObservation::default();
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_CORPUS_DEPTH {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push((path, depth.saturating_add(1)));
            } else if has_lua_extension(&path) {
                paths.push(path);
            }
        }
    }
    paths.sort();

    out.files = paths.len();
    for path in &paths {
        let label = path.to_string_lossy().into_owned();
        match std::fs::read(path) {
            Ok(bytes) => {
                let name = format!("file `{}'", path.display());
                match sf_lua::parse(&name, &bytes) {
                    Ok(chunk) => {
                        out.set.observe_chunk(&chunk, index);
                        out.parsed = out.parsed.saturating_add(1);
                    }
                    Err(error) => out.parse_failures.push(format!("{label}: {error}")),
                }
            }
            Err(error) => out.read_failures.push(format!("{label}: {error}")),
        }
    }
    out
}

fn has_lua_extension(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some(extension) => extension.eq_ignore_ascii_case("lua"),
        None => false,
    }
}

/// The lower-bound arity the generated census ([`crate::observed_table`]) recorded for a
/// register declaration, or `None` when the register does not list the name.
///
/// This returns the same value as indexing [`crate::observed_table::OBSERVED_ARITY`] by the
/// declaration's position; it never returns [`Arity::Known`].
pub fn observed_arity(name: &str) -> Option<Arity> {
    let position = SURFACE.iter().position(|entry| entry.name == name)?;
    crate::observed_table::OBSERVED_ARITY.get(position).copied()
}

/// Every declaration's observed arity, in register order.
pub fn observed_arities() -> &'static [Arity] {
    &crate::observed_table::OBSERVED_ARITY
}
